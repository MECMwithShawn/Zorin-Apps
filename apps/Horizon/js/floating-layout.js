import { settings,setSetting,onSettings } from './state.js';
import { savedBounds } from './bounds-fit.js';
import { registerPanelLayout,fitSavedPanelGroup,panelPreviewActive,beginPanelGesture,previewPanelGesture,finishPanelGesture,joinCurrentPanels,detachPanel } from './panel-join.js';
import { attachPanelEdges,resizePanel,wobblePanel } from './panel-gestures.js';
export function initFloatingLayout({id,layer,head,move,resize,reset,key,minHeight=100,onReset=()=>{},onPaint=()=>{}}){
  let gesture;
  const view=()=>({width:document.documentElement.clientWidth,height:innerHeight});
  const read=()=>{const b=layer.getBoundingClientRect();return{x:layer.dataset.floating==='true'?parseFloat(layer.style.left):b.x,y:layer.dataset.floating==='true'?parseFloat(layer.style.top):b.y,width:layer.offsetWidth,height:layer.offsetHeight};};
  function paint(raw,group=false){
    const v=view(),clamp=(n,a,b)=>Math.max(a,Math.min(b,n)),width=clamp(raw.width,Math.min(240,v.width-16),v.width-16),height=clamp(raw.height,Math.min(group?1:minHeight,v.height-16),v.height-16);
    const box={x:clamp(raw.x,8,Math.max(8,v.width-width-8)),y:clamp(raw.y,8,Math.max(8,v.height-height-8)),width,height};
    layer.dataset.floating='true';if(layer.parentElement!==document.body)document.body.append(layer);
    Object.assign(layer.style,{left:`${box.x}px`,top:`${box.y}px`,width:`${width}px`,height:`${height}px`});onPaint(true);return box;
  }
  function apply(){if(gesture||panelPreviewActive()||layer.hidden)return;if(fitSavedPanelGroup(id))return;if(settings[key])paint(savedBounds(settings,key)||settings[key]);else{const wasFloating=layer.dataset.floating==='true';delete layer.dataset.floating;for(const p of ['left','top','width','height'])layer.style.removeProperty(p);onPaint(false);if(wasFloating)onReset();}}
  function save(box){setSetting(key,box);joinCurrentPanels(id,box);}
  function finish(commit){if(!gesture)return;const old=gesture;gesture=null;if(old.target.hasPointerCapture(old.pointer))old.target.releasePointerCapture(old.pointer);delete layer.dataset.manipulating;wobblePanel(layer,0,true);const handled=finishPanelGesture(old.group,commit&&old.moved);if(commit&&old.moved&&!handled)save(read());else if(!handled)apply();layer.dispatchEvent(new Event('layoutend'));}
  function start(e,kind){if(gesture||!e.isPrimary||e.button!==0)return;if(kind==='move'&&e.target.closest('a,input,select,textarea,summary,[role=button],button')!==move&&e.target.closest('a,input,select,textarea,summary,[role=button],button'))return;
    e.preventDefault();e.stopPropagation();const box=read();gesture={pointer:e.pointerId,target:e.currentTarget,kind,box,x:e.clientX,y:e.clientY,moved:false,group:beginPanelGesture(id,kind,box,e.altKey)};paint(box);gesture.target.setPointerCapture(e.pointerId);(kind==='move'?move:resize).focus({preventScroll:true});
  }
  function update(e){if(e.pointerId!==gesture?.pointer)return;const dx=e.clientX-gesture.x,dy=e.clientY-gesture.y;if(!gesture.moved&&Math.hypot(dx,dy)<3)return;gesture.moved=true;layer.dataset.manipulating='true';const b=gesture.box;const box=paint(gesture.kind==='move'?{...b,x:b.x+dx,y:b.y+dy}:resizePanel(b,gesture.kind==='resize'?'se':gesture.kind,dx,dy,view(),240,minHeight));previewPanelGesture(gesture.group,box,e.altKey);if(!gesture.group.joined)wobblePanel(layer,dx-(gesture.dx||0));gesture.dx=dx;}
  for(const [target,kind]of [[head,'move'],[resize,'resize'],...attachPanelEdges(layer)]){target.addEventListener('pointerdown',e=>start(e,kind));target.addEventListener('pointermove',update);target.addEventListener('pointerup',e=>{if(e.pointerId===gesture?.pointer)finish(true);});for(const event of ['pointercancel','lostpointercapture'])target.addEventListener(event,e=>{if(e.pointerId===gesture?.pointer)finish(false);});}
  for(const [target,kind]of [[move,'move'],[resize,'resize']])target.addEventListener('keydown',e=>{const arrows={ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,-1],ArrowDown:[0,1]};if(!arrows[e.key]||gesture)return;e.preventDefault();e.stopPropagation();const [x,y]=arrows[e.key],step=e.shiftKey?1:10,b=read();if(kind==='move'){b.x+=x*step;b.y+=y*step;}else{b.width+=x*step;b.height+=y*step;}save(paint(b));});
  reset?.addEventListener('click',()=>{finish(false);detachPanel(id);setSetting(key,null);apply();onReset();});
  document.addEventListener('keydown',e=>{if(e.key==='Escape'&&gesture){finish(false);e.preventDefault();}});
  window.addEventListener('resize',()=>{finish(false);apply();});
  onSettings(path=>{if(path===key||path==='calendarVisible')apply();});
  new ResizeObserver(()=>onPaint(!!settings[key]||!!gesture||layer.dataset.floating==='true')).observe(layer);
  registerPanelLayout(id,{layer,read,paint,apply});apply();return {apply,paint,read};
}
