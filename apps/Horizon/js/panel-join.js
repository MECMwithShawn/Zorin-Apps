import { $, h, settings, setSetting, onSettings } from './state.js';
import { savedBounds } from './bounds-fit.js';
const layouts=new Map(), keys={command:'commandBounds',resource:'resourceBounds',sites:'sitesBounds',calendar:'calendarBounds'};
const minimum={command:125,resource:160,sites:100,calendar:300};
let active=null,preview=null,painting=false;
const viewport=()=>({width:document.documentElement.clientWidth,height:innerHeight});
const visible=l=>l && !l.layer.hidden && l.layer.getClientRects().length;
const clamp=(v,min,max)=>Math.max(min,Math.min(max,v));
function configured(){return Array.isArray(settings.dashboardPanelOrder)?[...new Set(settings.dashboardPanelOrder)].filter(id=>keys[id]):settings.dashboardStackFirst==='resource'?['resource','command']:['command','resource'];}
function members(){return settings.dashboardStack?configured().filter(id=>visible(layouts.get(id))):[];}
function currentBoxes(){return Object.fromEntries([...layouts].map(([id,l])=>[id,l.read()]));}
export function joinedGroupBounds(order,source,box,others,view,gap=0){
  const width=clamp(box.width,Math.min(380,view.width-16),Math.max(1,view.width-16));
  const heights=Object.fromEntries(order.map(id=>[id,Math.max(minimum[id]||100,(id===source?box:others[id])?.height||minimum[id]||100)]));
  const available=Math.max(order.length,view.height-16-gap*(order.length-1));
  const total=Object.values(heights).reduce((a,b)=>a+b,0);
  if(total>available)for(const id of order)heights[id]*=available/total;
  const height=Object.values(heights).reduce((a,b)=>a+b,0)+gap*(order.length-1);
  const before=order.slice(0,order.indexOf(source)).reduce((n,id)=>n+heights[id]+gap,0);
  const x=clamp(box.x,8,Math.max(8,view.width-width-8));let y=clamp(box.y-before,8,Math.max(8,view.height-height-8));
  return Object.fromEntries(order.map(id=>{const b={x,y,width,height:heights[id]};y+=heights[id]+gap;return [id,b];}));
}
const opposite=id=>id==='command'?'resource':'command';
export function joinedPanelBounds(source,box,other,view,first='command',gap=0){return joinedGroupBounds([first,opposite(first)],source,box,{[opposite(source)]:other},view,gap);}
export function panelJoinCandidate(source,box,other,view){
  const overlap=Math.min(box.x+box.width,other.x+other.width)-Math.max(box.x,other.x);
  if(overlap<Math.min(box.width,other.width)*.45)return null;
  const before=Math.abs(box.y+box.height-other.y),after=Math.abs(box.y-other.y-other.height);
  if(Math.min(before,after)>32)return null;
  const first=before<after?source:opposite(source),y=first===source?other.y-box.height:other.y+other.height;
  return {first,boxes:joinedPanelBounds(source,{...box,x:other.x,y,width:Math.max(box.width,other.width)},other,view,first)};
}
function paint(boxes){painting=true;try{for(const [id,box]of Object.entries(boxes))layouts.get(id)?.paint(box,true);}finally{painting=false;}}
function save(boxes){for(const [id,box]of Object.entries(boxes))setSetting(keys[id],box);}
function syncAppearance(){
  const order=members(),grouped=order.length>1;
  for(const [id,l]of layouts){const index=order.indexOf(id),joined=grouped&&index>=0;l.layer.dataset.panelGroup=joined?settings.dashboardStack:'free';l.layer.dataset.panelPart=index===0?'first':index===order.length-1?'last':'middle';l.unlink.hidden=!joined;}
  const select=$('panelGrouping');if(select)select.value=settings.dashboardStack||'free';
  const resources=layouts.get('resource')?.layer;
  if(resources)for(const [id,l]of layouts)if(id!=='resource')l.layer.style.setProperty('--resource-glass',getComputedStyle(resources).getPropertyValue('--resource-glass').trim()||'.22');
}
export function detachPanel(source){const order=configured().filter(id=>id!==source);setSetting('dashboardPanelOrder',order);if(order.length<2)setSetting('dashboardStack',false);syncAppearance();queueMicrotask(()=>fitSavedPanelGroup());}
export function registerPanelLayout(source,layout){
  const unlink=h('button',{type:'button',class:'panel-unlink',hidden:true,title:'Separate this section (or Alt-drag)',onclick:()=>detachPanel(source)},'Separate');
  layout.layer.querySelector('.command-launch-heading,.resource-head,.floating-head').append(unlink);
  layouts.set(source,{...layout,unlink});
  onSettings(path=>{if(['dashboardStack','dashboardStackFirst','dashboardPanelOrder','commandLayout','show.resources','show.sites','calendarVisible','resourceGlass','cardGlass'].includes(path))queueMicrotask(()=>{syncAppearance();fitSavedPanelGroup();});});
  new MutationObserver(()=>{syncAppearance();queueMicrotask(()=>fitSavedPanelGroup());}).observe(layout.layer,{attributes:true,attributeFilter:['hidden','class']});
  window.addEventListener('resize',()=>queueMicrotask(()=>fitSavedPanelGroup()));
  syncAppearance();queueMicrotask(()=>fitSavedPanelGroup());
}
export function fitSavedPanelGroup(source){
  if(active||painting)return false;
  const order=members();if(order.length<2||(source&&!order.includes(source)))return false;
  const boxes=Object.fromEntries(order.map(id=>[id,savedBounds(settings,keys[id])||layouts.get(id).read()]));
  paint(joinedGroupBounds(order,order[0],boxes[order[0]],boxes,viewport(),settings.dashboardStack==='stack'?12:0));return true;
}
export const panelPreviewActive=()=>!!active||painting;
function clearPreview(){preview?.remove();preview=null;}
function union(boxes){const all=Object.values(boxes),x=Math.min(...all.map(b=>b.x)),y=Math.min(...all.map(b=>b.y));return{x,y,width:Math.max(...all.map(b=>b.x+b.width))-x,height:Math.max(...all.map(b=>b.y+b.height))-y};}
function showPreview(boxes){if(!preview){preview=h('div',{class:'panel-join-preview',role:'status'},h('span',{},'Release to join · Alt keeps separate'));document.body.append(preview);}const b=union(boxes);Object.assign(preview.style,{left:`${b.x}px`,top:`${b.y}px`,width:`${b.width}px`,height:`${b.height}px`});}
export function beginPanelGesture(source,kind,box,detach=false){const order=members(),session={source,kind,box,others:currentBoxes(),order,joined:order.length>1&&order.includes(source)&&!detach,detach,gap:settings.dashboardStack==='stack'?12:0,candidate:null,boxes:null};active=session;return session;}
function candidate(session,box){
  const group=members().filter(id=>id!==session.source),targets=[];
  if(group.length)targets.push(group);
  for(const [id,l]of layouts)if(id!==session.source&&!group.includes(id)&&visible(l))targets.push([id]);
  let best=null;
  for(const target of targets){const others=Object.fromEntries(target.map(id=>[id,session.others[id]])),bounds=union(others);
    const overlap=Math.min(box.x+box.width,bounds.x+bounds.width)-Math.max(box.x,bounds.x);if(overlap<Math.min(box.width,bounds.width)*.45)continue;
    const before=Math.abs(box.y+box.height-bounds.y),after=Math.abs(box.y-bounds.y-bounds.height),distance=Math.min(before,after);if(distance>32||best&&distance>=best.distance)continue;
    const order=before<after?[session.source,...target]:[...target,session.source];
    const raw={...box,x:bounds.x,y:before<after?bounds.y-box.height:bounds.y+bounds.height,width:Math.max(box.width,bounds.width)};
    best={order,distance,boxes:joinedGroupBounds(order,session.source,raw,others,viewport())};
  }return best;
}
export function previewPanelGesture(session,box,noSnap=false){
  if(session.joined){session.boxes=joinedGroupBounds(session.order,session.source,box,session.others,viewport(),session.gap);paint(session.boxes);return session.boxes[session.source];}
  session.candidate=session.kind==='move'&&!session.detach&&!noSnap?candidate(session,box):null;if(session.candidate)showPreview(session.candidate.boxes);else clearPreview();return box;
}
export function finishPanelGesture(session,commit){
  clearPreview();if(!session){active=null;return false;}
  if(commit&&session.joined&&session.boxes){save(session.boxes);active=null;syncAppearance();return true;}
  if(commit&&session.candidate){setSetting('dashboardPanelOrder',session.candidate.order);setSetting('dashboardStack','combined');paint(session.candidate.boxes);save(session.candidate.boxes);active=null;syncAppearance();return true;}
  if(commit&&session.detach)detachPanel(session.source);
  active=null;if(!commit)for(const l of layouts.values())l.apply();return false;
}
export function joinCurrentPanels(source,box){const order=members();if(order.length<2||!order.includes(source)||!box)return;const boxes=joinedGroupBounds(order,source,box,currentBoxes(),viewport(),settings.dashboardStack==='stack'?12:0);paint(boxes);save(boxes);}
