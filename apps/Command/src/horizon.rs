//! Horizon uses a private native-messaging pipe, never a listening HTTP server.
use std::io::{Read, Write};
use serde_json::{json, Value};

fn dispatch(v: &Value) -> Result<Value, String> {
    match v["command"].as_str().unwrap_or("") {
        "mail_open" => crate::horizon_mail::open_message(v["id"].as_str().ok_or("Choose a message")?),
        "outlook_open" => crate::horizon_mail::open_outlook(),
        "mail_summary" => crate::horizon_mail::summary(),
        "state" => {
            let apps=crate::registry::load();
            let statuses=crate::probe::status_all(&apps);
            let settings=crate::registry::settings();
            Ok(json!({"apps": apps.iter().filter(|a|!settings.hidden.contains(&a.id)).map(|a| {
                let s=statuses.iter().find(|s|s["id"]==a.id).cloned().unwrap_or(Value::Null);
                json!({"id":a.id,"name":a.name,"tagline":a.tagline,"installed":s["installed"],"version":s["version"],"running":s["running"],"service":s["service"],"badge":s["badge"],"canLaunch":a.launch.is_some(),"canFolder":s["install_dir"].is_string(),"canUpdate":s["update"]["ahead"]==true,"canGet":a.release.is_some(),"download":s["download"],"remoteUpdate":s["release_ahead"]==true,"startWithCommand":settings.start_with_command.contains(&a.id)})
            }).collect::<Vec<_>>() }))
        },
        "action" => {
            let action=v["action"].as_str().unwrap_or("");
            if !matches!(action,"launch"|"folder"|"update"|"get") {return Err("This action is not available from Horizon.".into())}
            let id=v["id"].as_str().ok_or("Choose an app.")?;
            crate::act(id,action).map(|message|json!({"message":message}))
        },
        "autostart" => {
            let id=v["id"].as_str().ok_or("Choose an app.")?;
            crate::registry::find(id).ok_or("Unknown app.")?;
            let on=v["on"].as_bool().ok_or("Choose on or off.")?;
            let mut settings=crate::registry::settings();
            settings.start_with_command.retain(|a|a!=id);
            if on { settings.start_with_command.push(id.to_string()); }
            crate::registry::set_settings(settings)?;
            Ok(json!({"message":"Start with Command preference saved."}))
        },
        _ => Err("Unknown Horizon command.".into())
    }
}

pub fn run() {
    let mut input=std::io::stdin().lock();let mut output=std::io::stdout().lock();
    let mut downloads=Vec::<String>::new();
    loop {
        let mut size=[0u8;4];if input.read_exact(&mut size).is_err(){break}
        let size=u32::from_le_bytes(size) as usize;if size==0||size>16384{break}
        let mut data=vec![0u8;size];if input.read_exact(&mut data).is_err(){break}
        let request:Value=match serde_json::from_slice(&data){Ok(v)=>v,Err(_)=>break};
        let reply=match dispatch(&request){Ok(data)=>json!({"version":1,"requestId":request["requestId"],"data":data}),Err(e)=>json!({"version":1,"requestId":request["requestId"],"error":e})};
        if request["command"]=="action" && request["action"]=="get" && reply.get("error").is_none(){if let Some(id)=request["id"].as_str(){downloads.push(id.to_string());}}
        let Ok(bytes)=serde_json::to_vec(&reply) else{break};
        if bytes.len()>1024*1024 {break}
        if output.write_all(&(bytes.len() as u32).to_le_bytes()).and_then(|_|output.write_all(&bytes)).and_then(|_|output.flush()).is_err(){break}
    }
    // An explicitly requested installer download finishes even if Horizon closes.
    let started=std::time::Instant::now();
    while started.elapsed().as_secs()<3610 && downloads.iter().any(|id|crate::store::download_state(id).is_some_and(|d|d.state=="downloading"||d.state=="verifying")){std::thread::sleep(std::time::Duration::from_secs(1));}
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn rejects_arbitrary_actions(){for action in ["build","terminal","tray:0","powershell","link:0"]{assert!(dispatch(&json!({"command":"action","id":"command","action":action})).is_err());}}
    #[test] fn rejects_unknown_commands(){assert!(dispatch(&json!({"command":"exec","path":"cmd.exe"})).is_err());}
}
