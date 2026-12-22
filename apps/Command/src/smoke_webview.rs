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
        report.installButtons=[...document.querySelectorAll('article button[data-action="update"]')].map(el=>({{id:el.dataset.act,label:el.innerText,disabled:el.disabled}}));
        report.icons=[...document.querySelectorAll('article img')].map(el=>({{src:el.src,loaded:el.complete&&el.naturalWidth>0}}));
        window.ipc.postMessage(JSON.stringify(report));
      }},3000));
      window.addEventListener('DOMContentLoaded',()=>setInterval(()=>{{
        const ids=['windowMinimize','windowMaximize','windowClose','q','settingsBtn','addBtn'];
        const controls=Object.fromEntries(ids.map(id=>{{
          const el=document.getElementById(id), r=el.getBoundingClientRect();
          return [id,{{x:r.x,y:r.y,width:r.width,height:r.height,label:el.getAttribute('aria-label')}}];
        }}));
        window.ipc.postMessage(JSON.stringify({{chromeProbe:true,controls,
          maximized:document.documentElement.classList.contains('maximized'),
          active:document.activeElement.id,query:document.getElementById('q').value,
          settingsVisible:!document.getElementById('settings').hidden,
          innerWidth,innerHeight,errors}}));
      }},400));
    }})();"#)
}
pub fn receive(request: wry::http::Request<String>) {
    let Some(path)=report_path() else{return};
    if request.body().len()>2*1024*1024{return}
    if let Ok(value)=serde_json::from_str::<serde_json::Value>(request.body()) {
        let path=if value["chromeProbe"]==true {path.with_file_name("chrome.json")} else {path};
        if let Ok(bytes)=serde_json::to_vec_pretty(&value){let _=std::fs::write(path,bytes);}
    }
}
