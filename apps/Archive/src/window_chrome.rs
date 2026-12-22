//! The embedded header may request only these native window operations.
use serde::Deserialize;
use tao::window::ResizeDirection;
use wry::http::Request;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    State,
    Minimize,
    ToggleMaximize,
    Close,
    Drag,
    Resize { edge: Edge },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Nw,
}

impl From<Edge> for ResizeDirection {
    fn from(edge: Edge) -> Self {
        match edge {
            Edge::N => Self::North,
            Edge::Ne => Self::NorthEast,
            Edge::E => Self::East,
            Edge::Se => Self::SouthEast,
            Edge::S => Self::South,
            Edge::Sw => Self::SouthWest,
            Edge::W => Self::West,
            Edge::Nw => Self::NorthWest,
        }
    }
}

pub fn parse(request: &Request<String>) -> Option<Action> {
    if request.uri().to_string() != format!("{}/", crate::ORIGIN) || request.body().len() > 128 {
        return None;
    }
    // Serde's internally tagged unit variants otherwise ignore extra fields.
    let value: serde_json::Value = serde_json::from_str(request.body()).ok()?;
    let fields = value.as_object()?;
    let resizing = fields.get("action")?.as_str()? == "resize";
    if fields.len() != if resizing { 2 } else { 1 }
        || (resizing && !fields.contains_key("edge"))
    {
        return None;
    }
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_commands_require_local_page_and_known_action() {
        let request = |url: &str, body: &str| {
            Request::builder().uri(url).body(body.to_owned()).unwrap()
        };
        assert!(matches!(
            parse(&request(&format!("{}/", crate::ORIGIN), r#"{"action":"minimize"}"#)),
            Some(Action::Minimize)
        ));
        for url in ["https://example.com/", "axc://localhost.evil/", "axc://localhost:80/", "about:blank"] {
            assert!(parse(&request(url, r#"{"action":"close"}"#)).is_none());
        }
        for body in [
            r#"{"action":"launch","exe":"sh"}"#,
            r#"{"action":"resize","edge":"bad"}"#,
            r#"{"action":"close","extra":true}"#,
        ] {
            assert!(parse(&request(&format!("{}/", crate::ORIGIN), body)).is_none());
        }
        assert!(matches!(
            parse(&request(&format!("{}/", crate::ORIGIN), r#"{"action":"resize","edge":"se"}"#)),
            Some(Action::Resize { edge: Edge::Se })
        ));
    }
}

// Close is dispatched by the app's existing unsaved-work/tray policy.
pub fn apply(action: Action, window: &tao::window::Window, last: &mut Option<bool>) {
    match action {
        Action::State => *last = None,
        Action::Minimize => window.set_minimized(true),
        Action::ToggleMaximize => window.set_maximized(!window.is_maximized()),
        Action::Drag => { let _ = window.drag_window(); }
        Action::Resize { edge } if !window.is_maximized() => { let _ = window.drag_resize_window(edge.into()); }
        _ => {}
    }
}
pub fn sync(window: &tao::window::Window, web: &wry::WebView, last: &mut Option<bool>) {
    let max = window.is_maximized();
    if *last != Some(max) {
        let _ = web.evaluate_script(&format!("window.axentraWindowState?.({max})"));
        *last = Some(max);
    }
}
pub fn script() -> String {
    include_str!("window_chrome.js").replace("__CHROME_PROBE__", if std::env::var_os("AXENTRA_CHROME_REPORT").is_some() { "true" } else { "false" })
}
pub fn probe(request: &Request<String>) -> bool {
    if request.uri().to_string() != format!("{}/", crate::ORIGIN) { return false; }
    if let Some(path) = std::env::var_os("AXENTRA_CHROME_REPORT") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(request.body()) {
            if v["chromeProbe"] == true {
                let path = std::path::PathBuf::from(path);
                let tmp = path.with_extension("tmp");
                if std::fs::write(&tmp, request.body()).is_ok() { let _ = std::fs::rename(tmp, path); }
                return true;
            }
        }
    }
    false
}
