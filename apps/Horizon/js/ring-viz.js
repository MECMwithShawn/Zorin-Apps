import { Store, hasChrome } from './store.js';
import { settings, onSettings } from './state.js';

// The Ring layout while music plays: a waveform pulses around the ring with the music, while the seconds arc keeps
// going round as usual. Files stored on this computer (including the pinned song's copy) send their real levels from
// the player, and kicks are detected from the bass. YouTube and Spotify can't be measured, so those get a simulated
// drummer instead: its own tempo per song, irregular kicks, snares and hi-hats, phrases that build and drop. Nothing
// runs while music is paused, the tab is hidden, or another layout is showing.

const BANDS = 36;
const N = BANDS * 2; // points around the ring: the bands mirrored left and right, bass at the top
const reduced = matchMedia('(prefers-reduced-motion: reduce)');

let ring = null; // the .ring element of the current Ring layout
let canvas = null;
let music = null;
let port = null;
let levels = null; // the latest real bands (0–255), or null
let levelsAt = 0;
let smooth = new Float32Array(BANDS);
let raf = 0;
let connectedAt = 0;
let unsubscribed = true;
let last = 0; // previous frame time (s)
let kick = 0; // 0–1, jumps on a kick and decays
let spin = 0; // the shape slowly turns, faster on kicks
let hit = false; // a new kick this frame (ripples and particle bursts start on it)
let ripples = [];
let sparks = [];
// Settings: clock menu, Music visualizer.
export const VIZ_STYLES = { wave: 'Wave', bars: 'Bars', ripples: 'Ripples', particles: 'Particles', off: 'Off' };
const style = () => (VIZ_STYLES[settings.vizStyle] ? settings.vizStyle : 'wave');
// Real audio: automatic gain and beat detection.
let peak = 0.3;
let bassAvg = 0;
let lastKick = 0;

const playing = () => !!music?.item && !!music.playing;
// Files on this computer can be measured; embedded YouTube and Spotify can't.
const measurable = () => music?.item?.kind === 'local' || music?.source === 'copy';
const clamp = (x, lo, hi) => Math.min(hi, Math.max(lo, x));

function connect() {
  if (!hasChrome || port) return;
  try {
    port = chrome.runtime.connect({ name: 'viz' });
    connectedAt = performance.now();
    port.onMessage.addListener((m) => { if (Array.isArray(m?.bands)) { levels = m.bands; levelsAt = performance.now(); } });
    port.onDisconnect.addListener(() => { port = null; });
  } catch { port = null; }
}
const disconnect = () => { try { port?.disconnect(); } catch { /* gone */ } port = null; levels = null; };

// ---------- Real levels ----------
function fromAudio(t) {
  const raw = Float32Array.from({ length: BANDS }, (_, i) => ((levels[i] ?? 0) / 255) * (1 + i * 0.03));
  // Automatic gain: quiet, even tracks (ambient) still fill the ring; loud ones don't flatten against the top.
  peak = Math.max(peak * 0.996, ...raw, 0.25);
  const out = raw.map((x) => clamp(Math.pow(x / peak, 1.5), 0, 1)); // a little extra contrast
  // A kick: the bass jumps well above its recent average.
  const bassNow = (out[0] + out[1] + out[2] + out[3] + out[4]) / 5;
  if (bassNow > bassAvg * 1.18 && bassNow > 0.3 && t - lastKick > 0.18) { kick = 1; lastKick = t; hit = true; }
  bassAvg = bassAvg * 0.93 + bassNow * 0.07;
  return out;
}

// ---------- Simulated drummer (YouTube, Spotify) ----------
const sim = { key: null, bpm: 120, next: 0, n: 0, kick: 0, snare: 0, hat: 0, boom: 0, energy: 0.7, nextDrop: 32, walk: new Float32Array(BANDS) };
const hashStr = (s) => { let h = 0; for (const ch of s) h = (h * 31 + ch.charCodeAt(0)) >>> 0; return h; };

function simulated(t, dt) {
  const key = music?.item ? `${music.item.kind}:${music.item.id ?? music.item.url}` : '';
  if (sim.key !== key) { // a new song: its own tempo
    Object.assign(sim, { key, bpm: 86 + (hashStr(key) % 56), next: t, n: 0, energy: 0.55 + Math.random() * 0.3, nextDrop: 24 + Math.floor(Math.random() * 24) });
  }
  const eighth = 60 / sim.bpm / 2;
  if (t - sim.next > 1) sim.next = t; // back from a pause: don't replay the missed beats
  while (t >= sim.next) {
    const n = sim.n++;
    const onBeat = n % 2 === 0;
    const beat = (n >> 1) % 4;
    const r = Math.random;
    if (onBeat && r() < 0.9) { sim.kick = 0.7 + r() * 0.3; hit = true; }
    else if (!onBeat && r() < 0.2 * sim.energy) sim.kick = Math.max(sim.kick, 0.45 + r() * 0.35); // ghost kick
    if (onBeat && (beat === 1 || beat === 3) && r() < 0.85) sim.snare = 0.55 + r() * 0.45;
    if (r() < 0.75) sim.hat = 0.25 + r() * 0.65 * sim.energy;
    if (n % 16 === 0) sim.energy = clamp(sim.energy + (r() - 0.45) * 0.4, 0.3, 1); // phrases build and fall
    if (n >= sim.nextDrop) { // a drop
      sim.energy = 1;
      sim.boom = 1;
      sim.kick = 1;
      hit = true;
      sim.nextDrop = n + 32 + Math.floor(r() * 64);
    }
    sim.next += eighth * (1 + (r() - 0.5) * 0.05); // a little human timing
  }
  sim.kick *= Math.exp(-dt * 7);
  sim.snare *= Math.exp(-dt * 9);
  sim.hat *= Math.exp(-dt * 16);
  sim.boom *= Math.exp(-dt * 1.2);
  if (sim.kick > 0.6 && sim.kick > kick) kick = sim.kick;
  const out = new Float32Array(BANDS);
  for (let i = 0; i < BANDS; i++) {
    sim.walk[i] = clamp((sim.walk[i] + (Math.random() - 0.5) * dt * 3) * Math.exp(-dt * 0.9), -0.3, 0.3);
    const low = Math.max(0, 1 - i / 9);
    const mid = Math.exp(-(((i - 15) / 6) ** 2));
    const high = Math.max(0, (i - 18) / 18);
    out[i] = clamp(0.1 + 0.18 * sim.energy + sim.kick * low * 0.95 + sim.snare * mid * 0.75 + sim.hat * high * 0.65 + sim.walk[i] + sim.boom * 0.35, 0, 1);
  }
  return out;
}

// ---------- Styles ----------
// Shared: g.c the centre, g.base just outside the ring (r 94 of a 200 viewBox), g.maxR the canvas edge, g.maxLen
// how far the music can reach. smooth[] holds the 36 bands (0 to 1), kick the current hit strength, hit a new hit.
const bandAt = (b) => { const band = b < BANDS ? b : N - 1 - b; return (smooth[band] * 2 + (smooth[band - 1] ?? smooth[band]) + (smooth[band + 1] ?? smooth[band])) / 4; };
const glow = (ctx, dpr, extra = 0) => { ctx.shadowColor = 'rgba(255, 255, 255, 0.9)'; ctx.shadowBlur = Math.max(0, 8 + kick * 30 + extra) * dpr; };

// Wave: layered glowing outlines of the spectrum.
function drawWave({ ctx, c, unit, dpr, base, maxR, maxLen }) {
  // A smooth, mirrored spectrum wrapped around the ring, drawn as layered glowing outlines that swell with the music
  // and jump on the kick: the look of music-channel visualizers. Inner layers echo the outer one, smaller and dimmer.
  const shape = (scale, twist) => {
    const pts = [];
    for (let b = 0; b < N; b++) {
      const v = bandAt(b);
      const a = (b / N) * Math.PI * 2 - Math.PI / 2 + Math.sin(spin + twist) * 0.12;
      const r = Math.min(maxR, base + (v * maxLen * (1 + kick * 0.45) + kick * unit * 0.022) * scale);
      pts.push([c + Math.cos(a) * r, c + Math.sin(a) * r]);
    }
    ctx.beginPath();
    // Through the midpoints, with the points as control points: a closed, smooth curve.
    const mid = (p, q) => [(p[0] + q[0]) / 2, (p[1] + q[1]) / 2];
    let m = mid(pts[N - 1], pts[0]);
    ctx.moveTo(m[0], m[1]);
    for (let i = 0; i < N; i++) {
      m = mid(pts[i], pts[(i + 1) % N]);
      ctx.quadraticCurveTo(pts[i][0], pts[i][1], m[0], m[1]);
    }
    ctx.closePath();
  };
  ctx.lineJoin = 'round';
  const layers = [[1, 0.95, 0.12, 0], [0.74, 0.6, 0.09, 0.9], [0.48, 0.4, 0.07, 1.8]];
  for (const [scale, line, fill, twist] of layers) {
    // Fill only the band between the ring and the outline, never over the clock.
    shape(scale, twist);
    ctx.moveTo(c + base, c);
    ctx.arc(c, c, base, 0, Math.PI * 2, true);
    ctx.fillStyle = `rgba(255, 255, 255, ${fill + kick * 0.14})`;
    ctx.fill('evenodd');
    shape(scale, twist);
    ctx.shadowColor = 'rgba(255, 255, 255, 0.9)';
    ctx.shadowBlur = (8 + kick * 30) * dpr;
    ctx.strokeStyle = `rgba(255, 255, 255, ${clamp(line + kick * 0.2, 0, 1)})`;
    ctx.lineWidth = Math.max(1.5, unit * (0.005 + kick * 0.004));
    ctx.stroke();
    ctx.shadowBlur = 0;
  }
}

// Bars: radial EQ bars, one per point around the ring, bass at the top.
function drawBars({ ctx, c, unit, dpr, base, maxR, maxLen }) {
  ctx.lineCap = 'round';
  ctx.lineWidth = Math.max(2, unit * 0.011);
  glow(ctx, dpr, -4);
  for (let b = 0; b < N; b++) {
    const v = bandAt(b);
    const a = (b / N) * Math.PI * 2 - Math.PI / 2 + spin * 0.15;
    const inner = base + unit * 0.012;
    const outer = Math.min(maxR, inner + unit * 0.006 + v * maxLen * (1 + kick * 0.5));
    ctx.strokeStyle = `rgba(255, 255, 255, ${0.35 + v * 0.6})`;
    ctx.beginPath();
    ctx.moveTo(c + Math.cos(a) * inner, c + Math.sin(a) * inner);
    ctx.lineTo(c + Math.cos(a) * outer, c + Math.sin(a) * outer);
    ctx.stroke();
  }
  ctx.shadowBlur = 0;
}

// Ripples: a ring bursts outward from the clock on every hit, over a halo that breathes with the bass.
function drawRipples({ ctx, c, unit, dpr, dt, base, maxR, maxLen }) {
  if (hit) ripples.push({ r: base, life: 1, w: 1 + kick * 2 });
  const bass = (smooth[0] + smooth[1] + smooth[2] + smooth[3]) / 4;
  const level = smooth.reduce((x, y) => x + y, 0) / BANDS;
  ripples = ripples.filter((rp) => {
    rp.r += dt * unit * (0.22 + level * 0.25);
    rp.life -= dt * 0.9;
    return rp.life > 0 && rp.r < maxR;
  });
  glow(ctx, dpr);
  for (const rp of ripples) {
    ctx.strokeStyle = `rgba(255, 255, 255, ${rp.life * 0.8})`;
    ctx.lineWidth = Math.max(1, unit * 0.004 * rp.w * rp.life);
    ctx.beginPath();
    ctx.arc(c, c, rp.r, 0, Math.PI * 2);
    ctx.stroke();
  }
  // The halo: a soft band whose width follows the bass and whose brightness follows the whole mix.
  const halo = Math.min(maxR, base + unit * 0.01 + bass * maxLen * 0.55);
  const grad = ctx.createRadialGradient(c, c, base, c, c, halo);
  grad.addColorStop(0, `rgba(255, 255, 255, ${0.18 + level * 0.35 + kick * 0.2})`);
  grad.addColorStop(1, 'rgba(255, 255, 255, 0)');
  ctx.shadowBlur = 0;
  ctx.fillStyle = grad;
  ctx.beginPath();
  ctx.arc(c, c, halo, 0, Math.PI * 2);
  ctx.arc(c, c, base, 0, Math.PI * 2, true);
  ctx.fill('evenodd');
}

// Particles: sparks thrown off the ring where the music is loudest, with a burst on every hit.
function drawParticles({ ctx, c, unit, dpr, dt, base, maxR }) {
  const emit = (b, power) => {
    const a = (b / N) * Math.PI * 2 - Math.PI / 2 + (Math.random() - 0.5) * 0.08;
    sparks.push({ a, r: base, v: unit * (0.08 + power * 0.35) * (0.6 + Math.random() * 0.8), life: 1, s: 0.6 + power * 1.6 });
  };
  for (let b = 0; b < N; b++) {
    const v = bandAt(b);
    if (Math.random() < v * v * dt * 9) emit(b, v);
  }
  if (hit) for (let k = 0; k < 40; k++) emit(Math.floor(Math.random() * N), 0.6 + Math.random() * 0.4);
  if (sparks.length > 900) sparks = sparks.slice(-900);
  sparks = sparks.filter((p) => {
    p.r += p.v * dt;
    p.v *= Math.exp(-dt * 1.4);
    p.life -= dt * 0.8;
    return p.life > 0 && p.r < maxR;
  });
  glow(ctx, dpr, -6);
  for (const p of sparks) {
    ctx.fillStyle = `rgba(255, 255, 255, ${Math.min(1, p.life * 1.1)})`;
    ctx.beginPath();
    ctx.arc(c + Math.cos(p.a) * p.r, c + Math.sin(p.a) * p.r, Math.max(1, unit * 0.0028 * p.s), 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.shadowBlur = 0;
  // A thin ring that brightens with the mix, so the sparks have somewhere to come from.
  const level = smooth.reduce((x, y) => x + y, 0) / BANDS;
  ctx.strokeStyle = `rgba(255, 255, 255, ${0.25 + level * 0.5 + kick * 0.25})`;
  ctx.lineWidth = Math.max(1, unit * 0.004);
  ctx.beginPath();
  ctx.arc(c, c, base + unit * 0.006, 0, Math.PI * 2);
  ctx.stroke();
}

const STYLE_DRAW = { wave: drawWave, bars: drawBars, ripples: drawRipples, particles: drawParticles };

// ---------- Drawing ----------
function draw(now) {
  raf = 0;
  if (!ring?.isConnected || !playing() || document.hidden) return stopDrawing();
  const size = ring.clientWidth;
  const dpr = devicePixelRatio || 1;
  const px = Math.round(canvas.clientWidth * dpr);
  if (canvas.width !== px) { canvas.width = px; canvas.height = px; }
  const ctx = canvas.getContext('2d');
  ctx.clearRect(0, 0, px, px);
  const t = now / 1000;
  const dt = clamp(t - (last || t), 0, 0.1);
  last = t;
  const real = levels && now - levelsAt < 500;
  // Our own file but no levels arriving (the player page started after we connected): connect again.
  if (!real && measurable() && now - connectedAt > 2000) { disconnect(); connect(); }
  const target = real ? fromAudio(t) : simulated(t, dt);
  for (let i = 0; i < BANDS; i++) smooth[i] += (target[i] - smooth[i]) * (target[i] > smooth[i] ? 0.7 : 0.22);
  kick *= Math.exp(-dt * 6);
  spin += dt * (0.08 + kick * 0.9);

  const c = px / 2;
  const unit = size * dpr;
  const g = { ctx, c, unit, dpr, dt, base: unit * 0.482, maxR: unit * 0.66, maxLen: unit * 0.15 };
  STYLE_DRAW[style()]?.(g);
  hit = false;
  // The disk bounces and glows on the kick.
  ring.style.setProperty('--pulse', kick.toFixed(3));
  raf = requestAnimationFrame(draw);
}

function startDrawing() {
  if (!ring || raf) return;
  if (style() === 'off') return;
  ring.classList.add('ring-music');
  if (reduced.matches) return; // no moving waveform for reduced motion; the seconds ring carries on as usual
  connect();
  last = 0;
  raf = requestAnimationFrame(draw);
}

function stopDrawing() {
  if (raf) { cancelAnimationFrame(raf); raf = 0; }
  disconnect();
  if (ring) {
    ring.classList.remove('ring-music');
    ring.style.removeProperty('--pulse');
    canvas?.getContext('2d').clearRect(0, 0, canvas.width, canvas.height);
  }
}

function update(next) {
  music = next ?? null;
  if (!playing()) return stopDrawing();
  startDrawing();
}

// Called by layouts.js when the Ring layout is shown (with its .ring element) or hidden (null).
export async function attachRingViz(ringEl) {
  stopDrawing();
  ring = ringEl;
  if (!ring) return;
  canvas = document.createElement('canvas');
  canvas.className = 'ring-viz';
  canvas.setAttribute('aria-hidden', 'true');
  ring.append(canvas);
  smooth = new Float32Array(BANDS);
  if (!hasChrome) return;
  if (unsubscribed) {
    unsubscribed = false;
    Store.onChange((key, value, area) => { if (key === 'music' && area === 'session' && ring) update(value); });
    document.addEventListener('visibilitychange', () => { if (ring && !document.hidden && playing()) startDrawing(); });
    onSettings((path) => { if (path === 'vizStyle' && ring) { stopDrawing(); ripples = []; sparks = []; if (playing()) startDrawing(); } });
  }
  update((await chrome.storage.session.get('music')).music);
}
