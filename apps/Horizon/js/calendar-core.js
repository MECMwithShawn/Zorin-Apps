import ICAL from './vendor/ical.js';
import { nextOccurrence,fmtDate } from './events-core.js';
export function localOccurrences(events,start,end){
  const out=[];for(const event of events){if(!/^\d{4}-\d{2}-\d{2}$/.test(event?.date||''))continue;let from=new Date(start);from.setHours(0,0,0,0);
    for(let i=0;i<400;i++){const date=nextOccurrence(event,from);if(!Number.isFinite(+date)||date>=end||date<from)break;const day=fmtDate(date);if(event.time){const [h,m]=event.time.split(':').map(Number);date.setHours(h,m,0,0);}out.push({id:`local:${event.id}:${day}`,localId:event.id,title:event.title||'Reminder',start:+date,end:event.time?+date+3600000:+new Date(date.getFullYear(),date.getMonth(),date.getDate()+1),allDay:!event.time,sourceId:'local',source:'Horizon',color:'#9de6d5'});if(!event.repeat||event.repeat==='none')break;from=new Date(date);from.setDate(from.getDate()+1);from.setHours(0,0,0,0);}
  }return out;
}
export function feedOccurrences(text,source,start,end){
  if(typeof text!=='string'||text.length>2000000)throw Error('Calendar exceeds the 2 MB limit.');
  const parsed=new ICAL.Component(ICAL.parse(text));if(parsed.name!=='vcalendar')throw Error('This is not an iCalendar feed.');
  ICAL.TimezoneService.reset();for(const z of parsed.getAllSubcomponents('vtimezone')){const tzid=z.getFirstPropertyValue('tzid');if(tzid)ICAL.TimezoneService.register(tzid,new ICAL.Timezone({component:z,tzid}));}
  const components=parsed.getAllSubcomponents('vevent');if(components.length>10000)throw Error('Calendar contains too many events.');
  const masters=new Map(),exceptions=[];
  for(const c of components){for(const key of ['dtstart','dtend','recurrence-id']){const tzid=c.getFirstProperty(key)?.getParameter('tzid');if(tzid&&!ICAL.TimezoneService.has(tzid))throw Error('Calendar contains a time zone without its definition. Export a complete iCalendar feed.');}if(!c.hasProperty('dtstart')){const cancelled=c.getFirstPropertyValue('status')==='CANCELLED'&&c.getFirstPropertyValue('recurrence-id');if(!cancelled)continue;c.addPropertyWithValue('dtstart',cancelled.clone());}const ev=new ICAL.Event(c);if(ev.isRecurrenceException())exceptions.push(ev);else masters.set(ev.uid||String(masters.size),ev);}
  for(const ev of exceptions)masters.get(ev.uid)?.relateException(ev);
  const out=[],seen=new Set();let iterations=0;
  function add(ev,a,b,key){if(ev.component.getFirstPropertyValue('status')==='CANCELLED')return;const from=a.toJSDate(),to=b.toJSDate();if(!Number.isFinite(+from)||!Number.isFinite(+to)||+from>=end||Math.max(+to,+from+1)<=start)return;const id=`${source.id}:${ev.uid}:${key}`;if(seen.has(id))return;seen.add(id);out.push({id,uid:ev.uid,title:ev.summary||'Untitled event',start:+from,end:Math.max(+to,+from+1),allDay:a.isDate,sourceId:source.id,source:source.name,color:source.color,location:ev.location||'',url:ev.component.getFirstPropertyValue('url')||''});}
  for(const ev of masters.values()){
    if(ev.component.getFirstPropertyValue('status')==='CANCELLED')continue;
    if(!ev.isRecurring()){add(ev,ev.startDate,ev.endDate,ev.startDate.toString());continue;}
    const it=ev.iterator();let next;while((next=it.next())){if(++iterations>60000)throw Error('Calendar recurrence is too large. Use a smaller date range feed.');if(+next.toJSDate()>=end)break;const occ=ev.getOccurrenceDetails(next);add(occ.item,occ.startDate,occ.endDate,next.toString());}
  }
  // Include moved exceptions whose original occurrence falls outside this window.
  for(const ev of exceptions)if(masters.get(ev.uid)?.component.getFirstPropertyValue('status')!=='CANCELLED')add(ev,ev.startDate,ev.endDate,ev.recurrenceId.toString());
  return out.sort((a,b)=>a.start-b.start).slice(0,2000);
}
