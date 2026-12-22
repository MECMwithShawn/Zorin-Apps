//! Explicit, isolated native-webview acceptance probe. Disabled in ordinary launches.
use std::path::PathBuf;
fn report_path() -> Option<PathBuf> {
    if !std::env::args().any(|a|a=="--smoke-test") { return None; }
    std::env::var_os("AXENTRA_SMOKE_REPORT").map(PathBuf::from).filter(|p|p.is_absolute())
}
pub fn script(api: &str, method: &str, headers: &str) -> String {
    if report_path().is_none() { return String::new(); }
    format!(r#"(() => {{
      const errors=[];
      window.addEventListener('error',e=>errors.push(String(e.message)));
      window.addEventListener('unhandledrejection',e=>errors.push(String(e.reason)));
      window.addEventListener('DOMContentLoaded',()=>setTimeout(async()=>{{
        const report={{title:document.title,origin:location.origin,controls:document.querySelectorAll('button,input,select').length,text:document.body.innerText.length,errors}};
        try {{ const r=await fetch({api:?},{{method:{method:?},headers:{headers},...({method:?}==='POST'?{{body:'{{}}'}}:{{}})}}); report.status=r.status; report.api=await r.json(); }} catch(e) {{report.error=String(e);}}
        window.ipc.postMessage(JSON.stringify(report));
      }},3000));
    }})();"#)
}
pub fn receive(request: wry::http::Request<String>) {
    let Some(path)=report_path() else{return};
    if request.body().len()>2*1024*1024{return}
    if let Ok(value)=serde_json::from_str::<serde_json::Value>(request.body()) {
        if let Ok(bytes)=serde_json::to_vec_pretty(&value){let _=std::fs::write(path,bytes);}
    }
}
