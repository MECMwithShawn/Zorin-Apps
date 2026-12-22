use rusqlite::{Connection,OpenFlags};
use serde_json::{json,Value};
use std::path::Path;

pub fn summary()->Result<Value,String>{
 let mut results = Vec::new();
 let mut errors = Vec::new();
 let mut sources = Vec::new();
 for (source, result) in [("mail", read(&mail_database()?)), ("outlook", read_outlook())] {
  match result {
   Ok(mut data) if data["available"] == true => {
    if let Some(messages) = data["messages"].as_array_mut() { for m in messages { m["source"] = json!(source); if source == "outlook" { m["id"] = json!(format!("outlook:{}", m["id"].as_str().unwrap_or(""))); } } }
    // Both caches belong to the app now called Mail (the older one keeps its axentra-outlook name on disk).
    if !sources.contains(&"Mail") { sources.push("Mail"); }
    results.push(data);
   },
   Err(error) => errors.push(error),
   _ => {}
  }
 }
 if results.is_empty() { return Ok(json!({"available":false,"message":if errors.is_empty(){"Open Axentra Mail and sync your inbox.".to_string()}else{errors.join(" ")}})); }
 let unread:i64=results.iter().map(|d|d["unread"].as_i64().unwrap_or(0)).sum();
 let mut messages:Vec<Value>=results.iter().flat_map(|d|d["messages"].as_array().cloned().unwrap_or_default()).collect();
 messages.sort_by_key(|m| (std::cmp::Reverse(m["reason"]=="Possible phishing"),std::cmp::Reverse(m["unread"].as_bool().unwrap_or(false)),std::cmp::Reverse(m["received"].as_i64().unwrap_or(0))));
 messages.truncate(8);
 Ok(json!({"available":true,"unread":unread,"synced":0,"messages":messages,"cacheLabel":format!("Local inbox cache · {}",sources.join(" & ")),"warning":errors.join(" ")}))
}
fn read(path:&Path)->Result<Value,String>{
 if !path.is_file(){return Ok(json!({"available":false,"message":"Open Axentra Mail and connect your inbox to see important mail here."}));}
 let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"Mail cache is unavailable. Open Mail and try again.")?;
 db.busy_timeout(std::time::Duration::from_millis(500)).map_err(|e|e.to_string())?;
 query(&db).map_err(|_|"Mail summaries are unavailable. Update or open Axentra Mail and try again.".into())
}
fn query(db:&Connection)->rusqlite::Result<Value>{
 let counts=db.query_row("SELECT count(*),coalesce(sum(is_read=0),0) FROM messages WHERE folder IN (SELECT id FROM folders WHERE well_known='inbox')",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;
 let synced:i64=db.query_row("SELECT coalesce(max(synced),0) FROM folders WHERE well_known='inbox'",[],|r|r.get(0))?;
 let mut st=db.prepare("SELECT substr(coalesce(nullif(m.from_name,''),m.from_addr,'Unknown sender'),1,120),substr(coalesce(m.subject,'(No subject)'),1,240),m.received,coalesce(m.is_read,0),coalesce(m.flagged,0),coalesce(m.importance,''),coalesce(m.ai_reply,0),coalesce(m.ai_risk,''),coalesce(a.priority,''),substr(coalesce(a.deadline,''),1,100),substr(coalesce(a.action,m.ai_summary,''),1,240),m.id FROM messages m LEFT JOIN analysis a ON a.mid=m.id WHERE (m.folder IN (SELECT id FROM folders WHERE well_known='inbox') OR (m.folder IN (SELECT id FROM folders WHERE name='Quarantine') AND m.ai_risk='high')) AND (a.priority='important' OR m.flagged=1 OR m.importance='high' OR m.ai_reply=1 OR coalesce(a.deadline,'')<>'' OR m.ai_risk='high') ORDER BY (m.ai_risk='high') DESC,(m.is_read=0) DESC,m.received DESC LIMIT 8")?;
 let messages=st.query_map([],|r|{
  let risk:String=r.get(7)?;let reply:i64=r.get(6)?;let flagged:i64=r.get(4)?;let deadline:String=r.get(9)?;
  Ok(json!({"id":r.get::<_,String>(11)?,"sender":r.get::<_,String>(0)?,"subject":r.get::<_,String>(1)?,"received":r.get::<_,Option<i64>>(2)?,"unread":r.get::<_,i64>(3)?==0,"reason":if risk=="high"{"Possible phishing"}else if !deadline.is_empty(){"Deadline"}else if reply==1{"Needs reply"}else if flagged==1{"Flagged"}else{"Important"},"deadline":deadline,"summary":r.get::<_,String>(10)?}))
 })?.collect::<rusqlite::Result<Vec<Value>>>()?;
 Ok(json!({"available":true,"unread":counts.1,"synced":synced,"messages":messages}))
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn selects_attention_without_bodies(){
 let db=Connection::open_in_memory().unwrap();db.execute_batch("CREATE TABLE folders(id TEXT,well_known TEXT,name TEXT,synced INTEGER);CREATE TABLE messages(id TEXT,folder TEXT,from_name TEXT,from_addr TEXT,subject TEXT,received INTEGER,is_read INTEGER,flagged INTEGER,importance TEXT,ai_reply INTEGER,ai_risk TEXT,ai_summary TEXT);CREATE TABLE analysis(mid TEXT,priority TEXT,deadline TEXT,action TEXT);INSERT INTO folders VALUES('i','inbox','Inbox',123),('s','sentitems','Sent',124);INSERT INTO messages VALUES('1','i','Alice','','Important',10,0,1,'normal',0,'low','Summary'),('2','i','Bob','','Routine',11,0,0,'normal',0,'low',''),('3','s','Me','','Sent',12,0,1,'high',0,'low','');").unwrap();
 let v=query(&db).unwrap();assert_eq!(v["unread"],2);assert_eq!(v["messages"].as_array().unwrap().len(),1);assert_eq!(v["messages"][0]["subject"],"Important");assert!(v["messages"][0].get("body").is_none());assert_eq!(v["synced"],123);
 }
 #[test]fn missing_cache_is_not_created(){let p=std::env::temp_dir().join(format!("absent-mail-{}",std::process::id())).join("mail.db");assert_eq!(read(&p).unwrap()["available"],false);assert!(!p.exists());}
}

/// Only a cached message ID and the registered Mail executable are accepted.
pub fn open_message(id:&str)->Result<Value,String>{
 if let Some(outlook_id)=id.strip_prefix("outlook:") {
  let number=outlook_id.parse::<i64>().map_err(|_|"Invalid message identifier")?;
  let db=Connection::open_with_flags(outlook_database()?,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"Open Axentra Mail and sync first")?;
  let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1)",[number],|r|r.get(0)).map_err(|_|"Mail cache unavailable")?;
  if !exists{return Err("This message is no longer in Mail's cache. Refresh the card.".into());}
  return open_outlook();
 }
 if id.is_empty()||id.len()>4096||id.chars().any(char::is_control){return Err("Invalid message identifier".into());}
 let db=Connection::open_with_flags(mail_database()?,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"Open Axentra Mail and sync first")?;
 db.busy_timeout(std::time::Duration::from_millis(500)).map_err(|e|e.to_string())?;
 let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1)",[id],|r|r.get(0)).map_err(|_|"Mail cache unavailable")?;
 if !exists{return Err("This message is no longer in Mail's cache. Refresh the card.".into());}
 let app=crate::registry::find("mail").ok_or("Axentra Mail is not registered")?;
 let exe=app.launch.as_ref().and_then(|l|l.exe.as_ref()).ok_or("Axentra Mail has no launch command")?;
 let target=crate::exe_target(&app,exe);
 if !Path::new(&target).is_file(){return Err("Install Axentra Mail first".into());}
 crate::win::shell_open(&target,&crate::quote_args(&["--open-message".into(),id.into()]),"open")?;
 Ok(json!({"message":"Opening message in Axentra Mail…"}))
}

fn mail_database()->Result<std::path::PathBuf,String>{
 #[cfg(windows)]
 {Ok(std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Mail data folder unavailable")?).join(r"Axentra\Mail\mail.db"))}
 #[cfg(target_os="linux")]
 {Ok(crate::win::data_home().join("mail/mail.db"))}
}

fn outlook_database()->Result<std::path::PathBuf,String>{
 let base=std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).filter(|p|p.is_absolute())
  .or_else(||std::env::var_os("HOME").map(|h|std::path::PathBuf::from(h).join(".local/share"))).ok_or("Mail data folder unavailable")?;
 Ok(base.join("axentra-outlook/axentra.db"))
}
fn read_outlook()->Result<Value,String>{read_outlook_at(&outlook_database()?)}
/// The cache of the Mail app that started as Axentra Outlook; the messages people see say Mail.
fn read_outlook_at(path:&Path)->Result<Value,String>{
 if !path.is_file(){return Ok(json!({"available":false}));}
 let db=Connection::open_with_flags(path,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"Mail cache is unavailable.")?;
 db.busy_timeout(std::time::Duration::from_millis(500)).map_err(|e|e.to_string())?;
 query_outlook(&db).map_err(|_|"Mail summaries are unavailable. Open Mail and sync again.".into())
}
fn query_outlook(db:&Connection)->rusqlite::Result<Value>{
 let unread:i64=db.query_row("SELECT count(*) FROM messages m JOIN folders f ON f.id=m.folder_id WHERE f.role='inbox' AND m.is_read=0 AND m.is_draft=0 AND (m.snoozed_until IS NULL OR m.snoozed_until<=unixepoch())",[],|r|r.get(0))?;
 let mut st=db.prepare("SELECT cast(m.id AS TEXT),m.received_at,m.is_read,m.flag,m.is_pinned,substr(coalesce(nullif(json_extract(m.json,'$.from.name'),''),json_extract(m.json,'$.from.address'),'Unknown sender'),1,120),substr(coalesce(json_extract(m.json,'$.subject'),'(No subject)'),1,240),substr(coalesce(json_extract(m.json,'$.preview'),''),1,240),coalesce(json_extract(m.json,'$.flag_due'),''),coalesce(json_extract(m.json,'$.mentions_me'),0) FROM messages m JOIN folders f ON f.id=m.folder_id WHERE f.role='inbox' AND m.is_draft=0 AND (m.snoozed_until IS NULL OR m.snoozed_until<=unixepoch()) AND (m.flag='Flagged' OR m.is_pinned=1 OR json_extract(m.json,'$.importance')='High' OR json_extract(m.json,'$.mentions_me')=1) ORDER BY m.is_read,m.received_at DESC LIMIT 8")?;
 let messages=st.query_map([],|r|{
  let flag:String=r.get(3)?; let pinned:i64=r.get(4)?;let mention:i64=r.get(9)?;
  Ok(json!({"id":r.get::<_,String>(0)?,"received":r.get::<_,i64>(1)?,"unread":r.get::<_,i64>(2)?==0,"sender":r.get::<_,String>(5)?,"subject":r.get::<_,String>(6)?,"summary":r.get::<_,String>(7)?,"deadline":if flag=="Flagged" {r.get::<_,String>(8)?}else{String::new()},"reason":if flag=="Flagged"{"Flagged"}else if pinned==1{"Pinned"}else if mention==1{"Mentioned"}else{"Important"}}))
 })?.collect::<rusqlite::Result<Vec<Value>>>()?;
 Ok(json!({"available":true,"unread":unread,"messages":messages}))
}
pub fn open_outlook()->Result<Value,String>{
 // The app that owns this cache is registered as "mail" now; very old manifests used "outlook".
 let id=if crate::registry::find("mail").is_some(){"mail"}else{"outlook"};
 crate::act(id,"launch")?;
 Ok(json!({"message":"Opening Axentra Mail. Select the message in your inbox."}))
}
#[cfg(test)] mod outlook_tests {
 use super::*;
 #[test] fn filters_outlook_attention_and_keeps_bodies_private() {
  let db=Connection::open_in_memory().unwrap();
  db.execute_batch("CREATE TABLE folders(id INTEGER,role TEXT);CREATE TABLE messages(id INTEGER,json TEXT,folder_id INTEGER,received_at INTEGER,is_read INTEGER,is_draft INTEGER,is_pinned INTEGER,flag TEXT,snoozed_until INTEGER);INSERT INTO folders VALUES(1,'inbox'),(2,'sent');").unwrap();
  for (id,folder,flag,pinned,draft,snooze) in [(1,1,"Flagged",0,0,0),(2,1,"NotFlagged",0,0,0),(3,2,"Flagged",0,0,0),(4,1,"NotFlagged",1,0,0),(5,1,"Flagged",0,1,0),(6,1,"Flagged",0,0,i64::MAX)] {
   db.execute("INSERT INTO messages VALUES(?1,?2,?3,100,0,?4,?5,?6,?7)",rusqlite::params![id,json!({"from":{"name":"Alice","address":"a@example.com"},"subject":"Test","preview":"Preview","importance":"Normal","body":"PRIVATE"}).to_string(),folder,draft,pinned,flag,snooze]).unwrap();
  }
  let v=query_outlook(&db).unwrap();assert_eq!(v["unread"],3);assert_eq!(v["messages"].as_array().unwrap().len(),2);assert!(!v.to_string().contains("PRIVATE"));assert_eq!(v["messages"][0]["sender"],"Alice");
 }
 /// The app is called Mail now: its errors say so, while the "outlook:" ids and the axentra-outlook folder stay for upgrades.
 #[test] fn errors_name_mail_not_outlook() {
  assert_eq!(open_message("outlook:not-a-number").unwrap_err(),"Invalid message identifier");
  let dir=std::env::temp_dir().join(format!("axc-mail-names-{}",std::process::id()));std::fs::create_dir_all(&dir).unwrap();
  let broken=dir.join("axentra.db");std::fs::write(&broken,b"not a database").unwrap();
  let e=read_outlook_at(&broken).unwrap_err();assert!(e.contains("Mail")&&!e.contains("Outlook"),"{e}");
  assert_eq!(read_outlook_at(&dir.join("absent.db")).unwrap()["available"],false);
  assert!(outlook_database().map_or(true,|p|p.ends_with("axentra-outlook/axentra.db")));
  std::fs::remove_dir_all(dir).unwrap();
 }
}
