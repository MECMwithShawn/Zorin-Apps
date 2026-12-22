(() => {
  if (window.top !== window || !window.ipc) return;
  const send = (action, extra = {}) => window.ipc.postMessage(JSON.stringify({action, ...extra}));
  const selector = 'header.app-header';
  let maximized = false;
  const svg = path => `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="${path}"/></svg>`;
  const icons = {minimize: 'M3 8h10', maximize: 'M3 3h10v10H3z', restore: 'M5 3V1h10v10h-2 M1 5h10v10H1z', close: 'M3 3l10 10M13 3L3 13'};
  const controls = document.createElement('div'); controls.className = 'axentra-window-controls';
  controls.setAttribute('role', 'group'); controls.setAttribute('aria-label', 'Window controls');
  for (const [id, label, action, icon] of [
    ['windowMinimize', 'Minimize', 'minimize', 'minimize'],
    ['windowMaximize', 'Maximize', 'toggleMaximize', 'maximize'],
    ['windowClose', 'Close', 'close', 'close']]) {
    const b = document.createElement('button'); b.id = id; b.type = 'button';
    b.title = label; b.setAttribute('aria-label', label); b.innerHTML = svg(icons[icon]);
    b.onclick = () => send(action); controls.appendChild(b);
  }
  window.axentraWindowState = max => {
    maximized = max; document.documentElement.classList.toggle('axentra-maximized', max);
    const b = controls.querySelector('#windowMaximize');
    b.title = max ? 'Restore' : 'Maximize'; b.setAttribute('aria-label', b.title);
    b.innerHTML = svg(icons[max ? 'restore' : 'maximize']);
  };
  function start() {

    const header = document.querySelector(selector); if (!header) return;
    const mount = () => { if (controls.parentNode !== header) header.appendChild(controls); };
    mount(); new MutationObserver(mount).observe(header, {childList:true});
    const blank = e => !e.target.closest('button,input,select,textarea,a,[role=button],[contenteditable],.axentra-window-controls');
    let press;
    header.addEventListener('mousedown', e => { if (e.button === 0 && blank(e)) press = [e.clientX, e.clientY]; });
    header.addEventListener('mousemove', e => {
      if (press && (e.buttons & 1) && Math.hypot(e.clientX-press[0],e.clientY-press[1]) > 4) {
        press = null; send('drag');
      }
    });
    window.addEventListener('mouseup', () => { press = null; });
    header.addEventListener('dblclick', e => { if (e.button === 0 && blank(e)) { e.preventDefault(); send('toggleMaximize'); } });
    for (const edge of ['n','ne','e','se','s','sw','w','nw']) {
      const el = document.createElement('div'); el.className = 'axentra-resize'; el.dataset.edge = edge;
      el.onmousedown = e => { if (e.button === 0) { e.preventDefault(); send('resize', {edge}); } };
      document.body.appendChild(el);
    }
    send('state');
    if (__CHROME_PROBE__) setInterval(() => {
      const boxes = {};
      for (const b of header.querySelectorAll('button,input')) {
        const r = b.getBoundingClientRect(); if (!r.width || !r.height) continue;
        boxes[b.id || b.textContent.trim()] = {x:r.x,y:r.y,width:r.width,height:r.height,label:b.getAttribute('aria-label')};
      }
      const h = header.getBoundingClientRect();
      window.ipc.postMessage(JSON.stringify({chromeProbe:true, maximized, innerWidth, innerHeight, controls:boxes, header:{x:h.x,y:h.y,width:h.width,height:h.height}}));
    }, 150);
  }
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, {once:true}); else start();
})();
