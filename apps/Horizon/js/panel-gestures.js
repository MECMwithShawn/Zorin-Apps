import { $, h, settings, setSetting, onSettings } from './state.js';
export function resizePanel(b,edge,dx,dy,v,minWidth,minHeight){
  let left=b.x,top=b.y,right=b.x+b.width,bottom=b.y+b.height;
  const mw=Math.min(minWidth,v.width-16),mh=Math.min(minHeight,v.height-16);
  if(edge.includes('w'))left=Math.max(8,Math.min(right-mw,b.x+dx));
  if(edge.includes('e'))right=Math.min(v.width-8,Math.max(left+mw,right+dx));
  if(edge.includes('n'))top=Math.max(8,Math.min(bottom-mh,b.y+dy));
  if(edge.includes('s'))bottom=Math.min(v.height-8,Math.max(top+mh,bottom+dy));
  return {x:left,y:top,width:right-left,height:bottom-top};
}
export function attachPanelEdges(layer){
  return ['n','s','e','w','nw','ne','sw','se'].map(edge=>{
    const el=h('span',{class:'panel-edge','data-edge':edge,'aria-hidden':'true',title:'Drag edge to resize'});layer.append(el);return [el,edge];
  });
}
export function wobblePanel(layer,delta,settle=false){
  if(matchMedia('(prefers-reduced-motion: reduce)').matches)return;
  if(settle){layer.style.animation='panel-settle 420ms ease-out';layer.style.rotate='0deg';return;}
  const tilt=Math.max(-1.8,Math.min(1.8,delta*.1));
  layer.style.animation='none';layer.style.rotate=`${tilt}deg`;layer.style.setProperty('--panel-tilt',`${tilt}deg`);
}
