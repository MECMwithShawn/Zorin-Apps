import { $,h,settings,setSetting,onSettings } from './state.js';
import { Store } from './store.js';
import { fmtDate } from './events-core.js';
import { localOccurrences } from './calendar-core.js';
import { openForm } from './events.js';
import { initFloatingLayout } from './floating-layout.js';
import { loadSources,saveSources,refreshSource,addSource,removeSource,expandFeed } from './calendar-sources.js';
// Items marked done, by occurrence id ("source:uid:start" or "local:id:day") -> start time. Synced, so it is
// kept small: only recent items, at most 100 (chrome.storage.sync allows 8 KB per key).
let doneItems = {};
const DONE_KEY = 'calendarDone';
async function toggleDone(e) {
  const next = { ...doneItems };
  if (next[e.id]) delete next[e.id]; else next[e.id] = e.start;
  const keep = Date.now() - 60 * 86400000;
  doneItems = Object.fromEntries(Object.entries(next).filter(([, start]) => start >= keep).sort((a, b) => b[1] - a[1]).slice(0, 100));
  paint();
  await Store.set(DONE_KEY, doneItems, 'sync');
  window.dispatchEvent(new Event('calendar-done'));
}
function withDone(e, row) {
  const done = Boolean(doneItems[e.id]);
  return h('div', { class: `calendar-event-row${done ? ' done' : ''}` },
    button('', () => toggleDone(e), { class: 'calendar-check', 'aria-pressed': String(done), 'aria-label': done ? `Mark ${e.title} not done` : `Mark ${e.title} done`, title: done ? 'Mark not done' : 'Mark done' }),
    row);
}
let card,month=new Date(new Date().getFullYear(),new Date().getMonth(),1),selected=fmtDate(new Date()),sources=[],events=[],local=[],grid,agenda,label,syncText,sourceList,localToggle,layout,revision=0,lastRefresh=0,loading=false;
const midnight=s=>{const [y,m,d]=s.split('-').map(Number);return new Date(y,m-1,d);};
const dateLabel=d=>d.toLocaleDateString(undefined,{weekday:'long',month:'long',day:'numeric'});
const button=(label,action,props={})=>h('button',{type:'button',onclick:action,...props},label);
function range(){const start=new Date(month);start.setDate(1-start.getDay());const end=new Date(start);end.setDate(end.getDate()+42);return{start,end};}
function dayEvents(date){const end=new Date(date);end.setDate(end.getDate()+1);return events.filter(e=>e.start<+end&&e.end>+date);}
function paint(){
  label.textContent=month.toLocaleDateString(undefined,{month:'long',year:'numeric'});const {start}=range(),today=fmtDate(new Date());
  grid.replaceChildren(...Array.from({length:42},(_,i)=>{const day=new Date(start);day.setDate(day.getDate()+i);const key=fmtDate(day),items=dayEvents(day),dots=[...new Set(items.map(e=>e.color))].slice(0,3);return button('',()=>{selected=key;paint();},{class:`calendar-day${day.getMonth()!==month.getMonth()?' outside':''}${key===today?' today':''}${key===selected?' selected':''}`,'aria-label':`${dateLabel(day)}${items.length?`, ${items.length} events`:''}`,'aria-pressed':String(key===selected)}).appendChild(h('span',{},String(day.getDate()))).parentElement;}));
  for(const day of grid.children){const index=[...grid.children].indexOf(day),date=new Date(start);date.setDate(date.getDate()+index);const dots=[...new Set(dayEvents(date).map(e=>e.color))].slice(0,3);day.append(h('span',{class:'calendar-dots'},dots.map(color=>h('i',{style:`background:${color}`}))));}
  const date=midnight(selected),items=dayEvents(date);
  agenda.replaceChildren(h('div',{class:'calendar-agenda-head'},h('strong',{},dateLabel(date)),button('+ Reminder',()=>openForm({type:'event',date:selected,repeat:'none'}))),...items.map(e=>withDone(e,(()=>{
    const formatTime=value=>new Date(value).toLocaleTimeString(undefined,{hour:'numeric',minute:'2-digit',hour12:!settings.hour24});
    const time=e.allDay?'All day':formatTime(e.start);
    const body=[h('span',{class:'calendar-event-time'},time),h('span',{class:'calendar-event-copy'},h('strong',{},e.title),h('small',{},[e.source,e.location].filter(Boolean).join(' · ')))];
    const props={class:'calendar-event',style:`--event-color:${e.color||'#9de6d5'}`};
    if(e.localId)return button('',()=>openForm(local.find(x=>x.id===e.localId)||{}),props).appendChild(h('span',{class:'calendar-event-inner'},body)).parentElement;
    if(/^https?:\/\//i.test(e.url)){
      return h('a',{...props,href:e.url,target:'_blank',rel:'noopener noreferrer'},body);
    }
    return h('div',props,body);
  })())),...(!items.length?[h('p',{class:'calendar-empty'},'Nothing scheduled. A little room to breathe.')]:[]));
}
function paintSources(errors={}){
  sourceList.replaceChildren(...sources.map(source=>h('div',{class:'calendar-source'},h('label',{},h('input',{type:'checkbox',checked:source.enabled!==false,onchange:async e=>{source.enabled=e.target.checked;await saveSources(sources);}}),h('i',{style:`background:${source.color}`}),h('span',{},source.name,h('small',{},errors[source.id]|| (source.kind==='file'?'Imported .ics file · snapshot':'Subscribed calendar · read-only')))),button('Remove',async()=>{await removeSource(source.id,sources);},{'aria-label':`Remove ${source.name}`}))));
}
async function refresh(force=false){
  doneItems = await Store.get(DONE_KEY, {}, 'sync') || {};
  if(!card||card.hidden)return;
  const ticket=++revision;
  loading=true;
  syncText.textContent='Refreshing calendars…';
  try {
    sources=await loadSources();
    const data=await Store.getAll('sync');
    local=Object.entries(data).filter(([key])=>key.startsWith('event:')).map(([,event])=>event);
    const {start,end}=range(), errors={};
    const active=sources.filter(source=>source.enabled!==false);
    const results=await Promise.all(active.map(async source=>{
      try{
        const data=await refreshSource(source,force);
        if(data?.error)errors[source.id]=`${data.error}${data.text?' Showing saved events.':''}`;
        const events=data?.text?await expandFeed(data.text,source,start,end):[];
        return events;
      }catch(error){
        errors[source.id]=error.message;
        return [];
      }
    }));
    if(ticket!==revision)return;
    const localItems=localToggle.checked?localOccurrences(local,start,end):[];
    events=localItems.concat(results.flat()).sort((a,b)=>a.start-b.start);
    paint();paintSources(errors);
    lastRefresh=Date.now();
    const count=active.length+Number(localToggle.checked);
    syncText.textContent=Object.keys(errors).length
      ?'Some calendars need attention · open Calendars below'
      :`${count} calendars · updated ${new Date().toLocaleTimeString(undefined,{hour:'numeric',minute:'2-digit'})}`;
  }catch(error){if(ticket===revision)syncText.textContent='Could not load calendars. Try Refresh.';}
  finally{if(ticket===revision)loading=false;}
}

export async function initCalendarCard(){
  card=h('section',{id:'calendarCard',class:'calendar-card','aria-label':'Calendar'});
  const move=button('Calendar',()=>{},{class:'floating-move',title:'Drag Calendar; arrow keys move'}),resize=button('◢',()=>{},{class:'floating-resize','aria-label':'Resize Calendar; arrow keys resize'}),reset=button('Reset size & position',()=>{});
  const head=h('header',{class:'floating-head'},move,button('×',()=>{
    card.hidden = true;
    setSetting('calendarVisible',false);
  },{'aria-label':'Hide calendar card'}));
  label=h('h2',{});const change=n=>{month=new Date(month.getFullYear(),month.getMonth()+n,1);selected=fmtDate(month);refresh();};
  grid=h('div',{class:'calendar-grid'});agenda=h('div',{class:'calendar-agenda'});syncText=h('p',{class:'calendar-sync',role:'status'});sourceList=h('div',{});
  localToggle=h('input',{type:'checkbox',checked:await Store.get('calendarLocalEnabled',true),onchange:async()=>{await Store.set('calendarLocalEnabled',localToggle.checked);refresh();}});
  const name=h('input',{placeholder:'Calendar name (e.g. Work)',maxlength:80,'aria-label':'Calendar name'}),url=h('input',{type:'url',placeholder:'https://… calendar.ics','aria-label':'iCalendar subscription URL'}),addStatus=h('p',{role:'status',class:'calendar-sync'}),submit=button('Add calendar',()=>{}),file=h('input',{type:'file',accept:'.ics,text/calendar','aria-label':'Import calendar file'});
  const add=async picked=>{submit.disabled=true;file.disabled=true;addStatus.textContent='Adding calendar…';try{await addSource({name:name.value,url:url.value,file:picked},await loadSources());name.value='';url.value='';file.value='';addStatus.textContent='Calendar added.';}catch(e){addStatus.textContent=e.message;}finally{submit.disabled=false;file.disabled=false;}};
  const form=h('form',{class:'calendar-source-form',onsubmit:e=>{e.preventDefault();add();}},name,url,submit);submit.type='submit';file.addEventListener('change',()=>{if(file.files[0])add(file.files[0]);});
  const details=h('details',{class:'calendar-settings'},h('summary',{},'Calendars & appearance'),h('label',{class:'calendar-local'},localToggle,' Horizon reminders'),sourceList,
    h('p',{},'Combine Google Calendar, Outlook and other calendars using their iCalendar subscription links. Feeds refresh every 15 minutes while this card is visible. Imported files are snapshots.'),
    h('div',{class:'calendar-help-links'},h('a',{href:'https://support.google.com/calendar/answer/37648',target:'_blank',rel:'noopener'},'Get a Google iCal link'),h('a',{href:'https://support.microsoft.com/en-us/outlook/sharing/share-an-outlook-calendar-as-view-only-with-others',target:'_blank',rel:'noopener'},'Publish an Outlook calendar')),
    form,h('label',{class:'calendar-import'},'Or import an .ics file',file),addStatus,h('p',{},'Private calendar links and downloaded events stay in this browser profile. They are excluded from Horizon backups.'),
    h('label',{class:'calendar-opacity'},'Background opacity',h('input',{type:'range',min:0,max:100,value:settings.calendarGlass,'aria-label':'Calendar background opacity',oninput:e=>setSetting('calendarGlass',Number(e.target.value))})),reset);
  card.append(head,h('div',{class:'calendar-scroll'},h('div',{class:'calendar-month'},label,h('div',{},button('‹',()=>change(-1),{'aria-label':'Previous month'}),button('Today',()=>{month=new Date(new Date().getFullYear(),new Date().getMonth(),1);selected=fmtDate(new Date());refresh();}),button('›',()=>change(1),{'aria-label':'Next month'}))),h('div',{class:'calendar-weekdays','aria-hidden':'true'},['S','M','T','W','T','F','S'].map(d=>h('span',{},d))),grid,agenda,h('div',{class:'calendar-sync-row'},syncText,button('Refresh',()=>refresh(true))),details),resize);document.body.append(card);
  const visibility=()=>{card.hidden=!settings.calendarVisible;card.style.setProperty('--calendar-glass',String(Math.max(0,Math.min(100,Number(settings.calendarGlass)||0))/100));};visibility();
  layout=initFloatingLayout({id:'calendar',layer:card,head,move,resize,reset,key:'calendarBounds',minHeight:320});
  $('upcomingView')?.append(button('Show calendar card',()=>setSetting('calendarVisible',!settings.calendarVisible),{class:'small-btn'}));
  onSettings(path=>{if(['calendarVisible','calendarGlass'].includes(path)){visibility();layout.apply();if(path==='calendarVisible')refresh();}if(path==='hour24')paint();});
  window.addEventListener('calendar-sources',()=>refresh());Store.onChange((key,value)=>{if(key===DONE_KEY){doneItems=value||{};paint();return;}if(key.startsWith('event:')||key==='calendarSourcesChanged')refresh();});
  document.addEventListener('visibilitychange',()=>{if(!document.hidden&&Date.now()-lastRefresh>900000)refresh();});setInterval(()=>{if(!document.hidden&&!loading&&Date.now()-lastRefresh>900000)refresh();},60000);
  paint();
  await refresh();
}
