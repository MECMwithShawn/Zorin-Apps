// Card positions are saved in pixels, together with the size of the window they were arranged in (vw, vh).
// In a window of another size the saved box is scaled around the 8px page margin, so a layout made on a
// large monitor keeps its shape on a laptop screen (and the other way round) instead of piling up at the edges.
// The saved values are never rewritten by this; only what is painted changes.
const MARGIN = 8;
const VISIBLE = {
  commandBounds: s => s.commandLayout !== 'hidden',
  resourceBounds: s => s.show?.resources !== false,
  sitesBounds: s => s.show?.sites !== false,
  calendarBounds: s => s.calendarVisible !== false,
  newsBounds: s => s.newsVisible !== false,
  mailCardBounds: s => s.mailCardVisible === true,
};
export const BOUNDS_KEYS = Object.keys(VISIBLE);
const isBox = b => !!b && typeof b === 'object' && [b.x, b.y, b.width, b.height].every(Number.isFinite);
const stamped = b => b.vw > 0 && b.vh > 0;
export const viewSize = () => ({ width: document.documentElement.clientWidth, height: innerHeight });

// Boxes saved before 0.6.16 carry no window size. Take the smallest window that holds every such card that is
// showing: exact while the window is at least as large as the one they were arranged in, a close guess otherwise.
export function referenceView(box, settings, view) {
  if (stamped(box)) return { width: box.vw, height: box.vh };
  let { width, height } = view;
  for (const key of BOUNDS_KEYS) {
    const b = settings[key];
    if (!isBox(b) || stamped(b) || !VISIBLE[key](settings)) continue;
    width = Math.max(width, b.x + b.width + MARGIN);
    height = Math.max(height, b.y + b.height + MARGIN);
  }
  return { width, height };
}

export function fitBounds(box, from, to) {
  const scale = (a, b) => { const s = Math.max(1, b - MARGIN * 2) / Math.max(1, a - MARGIN * 2); return Math.abs(s - 1) < .002 ? 1 : s; };
  const sx = scale(from.width, to.width), sy = scale(from.height, to.height);
  return { x: MARGIN + (box.x - MARGIN) * sx, y: MARGIN + (box.y - MARGIN) * sy, width: box.width * sx, height: box.height * sy };
}

// The saved box for a card, fitted to the current window; null when the card has no saved position.
export function savedBounds(settings, key, view = viewSize()) {
  const box = settings[key];
  if (!isBox(box)) return null;
  return fitBounds(box, referenceView(box, settings, view), view);
}

// Called for every saved card position: remember the window it was arranged in.
export function stampBounds(box, view = viewSize()) {
  if (!isBox(box)) return box;
  return { x: box.x, y: box.y, width: box.width, height: box.height, vw: view.width, vh: view.height };
}

// Before the first stamped save, pin the older boxes to the window size they are being shown for now, so
// they keep their place once the card that defined the guess has been moved.
export function stampLegacy(settings, view = viewSize()) {
  const out = {};
  for (const key of BOUNDS_KEYS) {
    const b = settings[key];
    if (!isBox(b) || stamped(b) || !VISIBLE[key](settings)) continue;
    const ref = referenceView(b, settings, view);
    out[key] = { x: b.x, y: b.y, width: b.width, height: b.height, vw: ref.width, vh: ref.height };
  }
  return out;
}
