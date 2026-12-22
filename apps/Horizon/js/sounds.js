import { $, h, settings, setSetting } from './state.js';
import { registerPanel, registerShortcut } from './ui.js';

// Ambient soundscapes synthesized with Web Audio: no audio files, works offline.

let ctx = null;
let master = null;
let playing = null; // { type, stop }
const buffers = {};

function audio() {
  if (!ctx) {
    ctx = new AudioContext();
    master = ctx.createGain();
    master.gain.value = settings.sound.volume;
    master.connect(ctx.destination);
  }
  if (ctx.state === 'suspended') ctx.resume();
  return ctx;
}

function noise(color, seconds = 8) {
  const key = `${color}:${seconds}`;
  if (buffers[key]) return buffers[key];
  const len = Math.floor(ctx.sampleRate * seconds);
  const buf = ctx.createBuffer(2, len, ctx.sampleRate);
  for (let ch = 0; ch < 2; ch++) {
    const d = buf.getChannelData(ch);
    let b0 = 0, b1 = 0, b2 = 0, b3 = 0, b4 = 0, b5 = 0, b6 = 0, last = 0;
    for (let i = 0; i < len; i++) {
      const w = Math.random() * 2 - 1;
      if (color === 'white') d[i] = w * 0.5;
      else if (color === 'pink') { // Paul Kellet's refined method
        b0 = 0.99886 * b0 + w * 0.0555179; b1 = 0.99332 * b1 + w * 0.0750759;
        b2 = 0.969 * b2 + w * 0.153852; b3 = 0.8665 * b3 + w * 0.3104856;
        b4 = 0.55 * b4 + w * 0.5329522; b5 = -0.7616 * b5 - w * 0.016898;
        d[i] = (b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362) * 0.11;
        b6 = w * 0.115926;
      } else { // brown
        last = (last + 0.02 * w) / 1.02;
        d[i] = last * 3.5;
      }
    }
  }
  return (buffers[key] = buf);
}

function source(color) {
  const s = ctx.createBufferSource();
  s.buffer = noise(color);
  s.loop = true;
  s.start(0, Math.random() * 4); // random offset decorrelates layers sharing a buffer
  return s;
}

function filter(type, frequency, Q = 0.7) {
  const f = ctx.createBiquadFilter();
  f.type = type;
  f.frequency.value = frequency;
  f.Q.value = Q;
  return f;
}

function gain(v) {
  const g = ctx.createGain();
  g.gain.value = v;
  return g;
}

function lfo(freq, depth, param) {
  const o = ctx.createOscillator();
  o.frequency.value = freq;
  const g = gain(depth);
  o.connect(g).connect(param);
  o.start();
  return o;
}

function chain(...nodes) {
  for (let i = 0; i < nodes.length - 1; i++) nodes[i].connect(nodes[i + 1]);
  return nodes;
}

function crackles(out, { rate = 1 } = {}) {
  let t;
  const burst = noise('white', 0.05);
  const pop = () => {
    const s = ctx.createBufferSource();
    s.buffer = burst;
    const g = gain(0);
    const now = ctx.currentTime;
    g.gain.setValueAtTime(0.15 + Math.random() * 0.5, now);
    g.gain.exponentialRampToValueAtTime(0.001, now + 0.015 + Math.random() * 0.05);
    chain(s, filter('highpass', 1500 + Math.random() * 3500), g, out);
    s.start(now);
    s.stop(now + 0.1);
    t = setTimeout(pop, (30 + Math.random() * (Math.random() < 0.25 ? 80 : 450)) / rate);
  };
  pop();
  return () => clearTimeout(t);
}

// Each builder wires nodes into `out` and returns a list of sources/oscillators plus cleanups.
const SOUNDS = {
  rain: { emoji: '🌧️', name: 'Rain', build(out) {
    const a = source('pink'); const b = source('brown');
    const ag = gain(0.55); const bg = gain(0.45);
    chain(a, filter('highpass', 450), filter('lowpass', 7000), ag, out);
    chain(b, filter('lowpass', 350), bg, out);
    const drops = gain(0.18);
    chain(drops, filter('lowpass', 3000), out);
    return [a, b, lfo(0.15, 0.08, ag.gain), crackles(drops, { rate: 0.6 })];
  } },
  ocean: { emoji: '🌊', name: 'Ocean', build(out) {
    const a = source('brown'); const b = source('pink');
    const ag = gain(0.45); const bg = gain(0.06);
    chain(a, filter('lowpass', 900), ag, out);
    chain(b, filter('bandpass', 1400, 0.6), bg, out);
    return [a, b, lfo(0.085, 0.4, ag.gain), lfo(0.085, 0.06, bg.gain)];
  } },
  wind: { emoji: '🌬️', name: 'Wind', build(out) {
    const a = source('white');
    const bp = filter('bandpass', 600, 1.4);
    const g = gain(0.7);
    chain(a, bp, g, out);
    return [a, lfo(0.06, 350, bp.frequency), lfo(0.13, 0.3, g.gain)];
  } },
  stream: { emoji: '🏞️', name: 'Stream', build(out) {
    const a = source('white'); const b = source('pink');
    const ag = gain(0.22); const bg = gain(0.4);
    chain(a, filter('bandpass', 2600, 0.8), ag, out);
    chain(b, filter('bandpass', 900, 1), bg, out);
    return [a, b, lfo(2.7, 0.05, ag.gain), lfo(0.4, 0.08, bg.gain)];
  } },
  fire: { emoji: '🔥', name: 'Fireplace', build(out) {
    const a = source('brown');
    const g = gain(0.75);
    chain(a, filter('lowpass', 650), g, out);
    return [a, lfo(0.3, 0.12, g.gain), crackles(out)];
  } },
  cafe: { emoji: '☕', name: 'Café hum', build(out) {
    const a = source('pink'); const b = source('brown');
    const ag = gain(0.35);
    chain(a, filter('bandpass', 500, 0.9), ag, out);
    chain(b, filter('lowpass', 220), gain(0.35), out);
    const clinks = gain(0.12);
    clinks.connect(out);
    return [a, b, lfo(0.5, 0.08, ag.gain), crackles(clinks, { rate: 0.25 })];
  } },
  white: { emoji: '⚪', name: 'White noise', build(out) { const a = source('white'); chain(a, gain(0.3), out); return [a]; } },
  pink: { emoji: '🌸', name: 'Pink noise', build(out) { const a = source('pink'); chain(a, gain(0.6), out); return [a]; } },
  brown: { emoji: '🟤', name: 'Brown noise', build(out) { const a = source('brown'); chain(a, gain(0.8), out); return [a]; } },
};

export function playSound(type) {
  stopSound();
  audio();
  const out = gain(0);
  out.connect(master);
  out.gain.linearRampToValueAtTime(1, ctx.currentTime + 1.2);
  const parts = SOUNDS[type].build(out);
  playing = {
    type,
    stop() {
      const now = ctx.currentTime;
      out.gain.cancelScheduledValues(now);
      out.gain.setValueAtTime(out.gain.value, now);
      out.gain.linearRampToValueAtTime(0, now + 0.5);
      setTimeout(() => {
        for (const p of parts) typeof p === 'function' ? p() : p.stop();
        out.disconnect();
      }, 600);
    },
  };
  setSetting('sound.type', type);
  render();
}

export function stopSound() {
  playing?.stop();
  playing = null;
  render();
}

export function toggleSound() {
  if (playing) stopSound();
  else playSound(settings.sound.type in SOUNDS ? settings.sound.type : 'rain');
}

// Three-note bell for timer transitions.
export function chime() {
  audio();
  const now = ctx.currentTime;
  [880, 1108.73, 1318.51].forEach((f, i) => {
    const o = ctx.createOscillator();
    o.type = 'sine';
    o.frequency.value = f;
    const g = gain(0);
    const t = now + i * 0.18;
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(0.22, t + 0.01);
    g.gain.exponentialRampToValueAtTime(0.001, t + 1.4);
    o.connect(g).connect(ctx.destination);
    o.start(t);
    o.stop(t + 1.5);
  });
}

// Browsers only allow audio after a gesture; call this from click handlers that may chime later.
export const primeAudio = () => audio();

function render() {
  $('soundBtn').classList.toggle('on', !!playing);
  $('soundBtn').title = playing ? `Playing: ${SOUNDS[playing.type].name}` : 'Soundscapes';
  for (const b of $('soundGrid').children) b.classList.toggle('active', b.dataset.type === playing?.type);
}

export function initSounds() {
  $('soundGrid').replaceChildren(...Object.entries(SOUNDS).map(([type, s]) => h('button', {
    class: 'sound-btn',
    'data-type': type,
    onclick: () => (playing?.type === type ? stopSound() : playSound(type)),
  }, h('span', { class: 'emoji' }, s.emoji), s.name)));
  const vol = $('soundVolume');
  vol.value = settings.sound.volume;
  vol.addEventListener('input', () => {
    if (master) master.gain.value = Number(vol.value);
  });
  vol.addEventListener('change', () => setSetting('sound.volume', Number(vol.value)));
  registerPanel('sounds', 'soundBtn', 'soundPanel');
  registerShortcut('m', 'Play / stop soundscape', toggleSound);
  render();
}
