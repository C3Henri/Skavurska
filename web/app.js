// Skavurska no navegador: mesma sala, senha e cifra do app; o vídeo vem pelo túnel.
'use strict';
const $ = id => document.getElementById(id);
const NOBODY = 255, MULTI = 128, HEAD = 15, CHUNK = 1150, MIN = 2.5e6, MAX = 40e6;
const now = () => performance.now();

let ws, core, mem, joined, me, people, watching, solo, sharing, rtt, low, echo, timer, peerSlow;

// Quem assiste a todos vê qualquer um; os bits de baixo dizem de quem é o som.
const sees = (w, id) => w !== NOBODY && ((w & MULTI) !== 0 || w === id);
const seen = () => people.some(p => p.id !== me && sees(p.watching, me));

// A chave sai da barra de endereço; só esta aba lembra dela.
const key = location.hash.slice(1) || sessionStorage.getItem('convite') || '';
if (key) sessionStorage.setItem('convite', key);
history.replaceState(null, '', '/');

const crypt = WebAssembly.instantiateStreaming(fetch('/skavurska.wasm'), {
  env: { random: (p, n) => crypto.getRandomValues(new Uint8Array(core.memory.buffer, p, n)) },
}).then(r => { core = r.instance.exports; });

function run(name, bytes) {
  const at = core.buffer();
  if (mem?.buffer !== core.memory.buffer) mem = new Uint8Array(core.memory.buffer);
  mem.set(bytes, at);
  const n = core[name](bytes.length);
  if (mem.buffer !== core.memory.buffer) mem = new Uint8Array(core.memory.buffer);
  return mem.slice(at, at + n);
}
let ready = false;
const send = m => {
  if (!ready || ws?.readyState !== 1) return;
  const p = run('seal', m);
  total.sent += p.length;
  ws.send(p);
};

let fade;
function say(text) {
  clearTimeout(fade);
  $('error').textContent = text;
  $('error').hidden = !text;
  if (text) fade = setTimeout(() => { $('error').hidden = true; }, 5000);
}

function reset() {
  joined = false; me = NOBODY; people = []; watching = NOBODY; solo = null;
  for (const id of [...speeches.keys()]) unspeech(id);
  cards.clear();
  rtt = 0; low = 1e9; echo = null; peerSlow = false; watch(NOBODY); grid();
}

// O relógio roda num Worker: em aba escondida os timers comuns quase param.
const clock = new Worker(URL.createObjectURL(new Blob(['setInterval(() => postMessage(0), 25)'])));
let ticks = 0;
clock.onmessage = () => {
  if (!joined) return;
  if (now() - alive > 6000) return drop();
  for (const f of feeds.values()) repair(f);
  if (++ticks % 8 === 0) { ping(); adapt(); }
  if (ticks % 40 === 0) stats();
};

// Caiu sem querer: volta sozinho por até um minuto, com o que estava no ar.
let raw, word, back = 0, alive = 0;

async function enter(e) {
  e.preventDefault();
  const name = $('name').value.trim(), pass = $('pass').value.trim();
  if (!name) return say('Falta o apelido');
  if ([...pass].length < 4) return say('Senha: 4 letras ou mais');
  if (!window.VideoDecoder) return say('Use Chrome ou Edge atualizado');
  try { raw = Uint8Array.from(atob(key.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0)); } catch { raw = []; }
  if (raw.length !== 40) return say('Peça o link de novo');
  say('');
  if (mine) { mine.name = name; keep(); }
  speaker();
  busy(true);
  reset();
  try { await crypt; } catch { return fail('Não consegui carregar'); }
  word = pass;
  back = 0;
  dial();
}

function dial() {
  ready = false;
  const s = ws = new WebSocket(location.origin.replace('http', 'ws'));
  s.binaryType = 'arraybuffer';
  clearTimeout(timer);
  timer = setTimeout(() => (back ? drop() : fail('Sala não encontrada')), back ? 7000 : 12000);
  s.onopen = () => s.send(run('hello', new Uint8Array([...raw, ...new TextEncoder().encode(word)])));
  s.onmessage = m => { if (s === ws) receive(new Uint8Array(m.data)); };
  s.onclose = () => { if (s === ws) joined || back ? drop() : fail('Sala não encontrada'); };
}

function drop() {
  clearTimeout(timer);
  if (joined) back = now() + 60000;
  if (now() > back) return fail('Conexão perdida');
  const s = ws;
  ws = null;
  s?.close();
  reset();
  draw();
  say('Voltando para a sala');
  timer = setTimeout(dial, 1500);
}

function busy(on) {
  $('enter').disabled = on;
  $('enter').lastElementChild.textContent = on ? 'ENTRANDO' : 'ENTRAR';
}

function fail(why) {
  clearTimeout(timer);
  const s = ws;
  ws = null;
  back = 0;
  s?.close();
  share(false);
  speak(false);
  reset();
  busy(false);
  $('room').hidden = true;
  $('home').hidden = false;
  if (document.fullscreenElement) document.exitFullscreen();
  $('lines').replaceChildren();
  $('toasts').replaceChildren();
  chatting(false);
  say(why);
}

function receive(p) {
  total.got += p.length;
  if (p[0] === 2 && !joined) {
    const at = core.buffer();
    new Uint8Array(core.memory.buffer).set(p, at);
    if (core.reply(p.length)) { ready = true; ping(); }
  } else if (p[0] === 4 && !joined) {
    if (back && p[5] !== 2) return drop();
    fail(({ 2: 'Senha errada', 3: 'Sala cheia' })[p[5]] || 'Sala não encontrada');
  } else if (p[0] === 3) {
    const m = run('open', p);
    if (m.length) { alive = now(); message(m); }
  }
}

function message(m) {
  const v = new DataView(m.buffer);
  if (m[0] === 0 && m.length > 16) {
    echo = [v.getUint32(1), now()];
    const stamp = v.getUint32(5);
    if (stamp) {
      const r = ((micros() - stamp - v.getUint32(9)) >>> 0) / 1000;
      if (r < 5000) { rtt = rtt ? rtt * 0.7 + r * 0.3 : r; low = Math.min(low * 1.002, r); }
    }
    peerSlow = m[15] !== 0;
    const list = [];
    for (let at = 16; m.length >= at + 4; at += 4 + m[at + 3]) {
      list.push({ id: m[at], sharing: m[at + 1] !== 0, watching: m[at + 2], name: new TextDecoder().decode(m.subarray(at + 4, at + 4 + m[at + 3])) });
    }
    me = m[m.length - 1];
    people = list;
    if (!joined) {
      joined = true;
      introduce();
      back = 0;
      if (out) out.key = true;
      clearTimeout(timer);
      busy(false);
      $('pass').value = '';
      $('home').hidden = true;
      $('room').hidden = false;
      say('');
    }
    follow();
  } else if (m[0] === 1 && m.length > HEAD) {
    if (m[1] !== me && sees(watching, m[1])) fragment(feed(m[1]), m, v);
  } else if (m[0] === 7) {
    if (m[1] !== me && feeds.has(m[1])) hear(feeds.get(m[1]), m, v);
  } else if (m[0] === 10 && m.length > 2 && m[1] !== me) {
    cards.set(m[1], { voice: m[2], photo: m.length > 3 ? 'data:image/jpeg;base64,' + btoa(String.fromCharCode(...m.subarray(3))) : '' });
    if (!m[2]) unspeech(m[1]);
    if (joined) draw();
  } else if (m[0] === 11 && mic && m[1] !== me) {
    const o = speechOf(m[1]);
    o.at = now();
    hear(o, m, v);
  } else if (m[0] === 8 && m.length >= 7) {
    heed(m[1], m[6], m.subarray(7));
  } else if (m[0] === 9) {
    const [q, ...list] = new TextDecoder().decode(m.subarray(1)).split('\n');
    results(q, list.filter(u => GIF.test(u)));
  } else if (m[0] === 3 && m[1] === me) {
    if (out) out.key = true;
  } else if (m[0] === 4) {
    fail('A sala fechou');
  }
}

const micros = () => Math.floor(now() * 1000) >>> 0;

function ping() {
  const name = new TextEncoder().encode([...$('name').value.trim()].slice(0, 14).join(''));
  const m = new Uint8Array(20 + name.length), v = new DataView(m.buffer);
  v.setUint32(1, micros() || 1);
  if (echo) { v.setUint32(5, echo[0]); v.setUint32(9, (now() - echo[1]) * 1000); }
  m.set([slow() ? 1 : 0, 0, sharing ? 1 : 0, watching, name.length], 15);
  m.set(name, 20);
  send(m);
}

const slow = () => rtt > low + 50;

const live = () => people.filter(p => p.sharing && p.id !== me).map(p => p.id);

// Mostra todo mundo que está no ar, ou só quem a pessoa escolheu.
function follow() {
  const on = live(), sound = watching & ~MULTI;
  if (!on.includes(solo)) solo = null;
  const main = on.includes(sound) ? sound : on[0];
  watch(solo ?? (on.length > 1 ? main | MULTI : on[0] ?? NOBODY));
  draw();
}

function choose(id) {
  solo = solo === id || live().length < 2 ? null : id;
  follow();
}

let last = '';
function draw() {
  $('say').textContent = people.length < 2 ? 'Chama a galera' : 'Quem começa?';
  const now = JSON.stringify([people, me, watching, sharing, voiceState(), mine?.photo, [...cards]]);
  if (now === last) return;
  last = now;
  $('people').replaceChildren(...people.map(p => {
    const b = document.createElement('button'), can = p.sharing && p.id !== me, own = p.id === me;
    const box = document.createElement('div'), c = own ? { voice: voiceState(), photo: mine?.photo } : cards.get(p.id);
    box.className = 'who';
    box.dataset.id = p.id;
    b.append(face(c?.photo, p.name), p.name);
    if (c?.voice) b.append(icon(c.voice === MUTED ? '#nomic' : '#micro'));
    b.className = 'person' + (can && sees(watching, p.id) ? ' on' : p.sharing ? ' live' : '');
    b.disabled = !can && !own;
    if (can) b.onclick = () => choose(p.id);
    if (own) b.onclick = profile;
    box.append(b);
    if (!own && c?.voice && mic) box.append(speechOf(p.id).knob);
    return box;
  }));
  grid();
}

// assistir

// Uma transmissão na tela: remontagem, decodificador e imagem de cada pessoa.
const feeds = new Map();

function tile(name, view) {
  const box = document.createElement('div'), tag = document.createElement('span');
  box.className = 'tile';
  tag.textContent = name;
  box.append(view, tag);
  return box;
}

const blank = () => ({ next: null, frames: new Map(), newest: -1 });

function feed(id) {
  let f = feeds.get(id);
  if (f) return f;
  const canvas = document.createElement('canvas');
  f = { id, name: people.find(p => p.id === id)?.name ?? '', voice: null, canvas, pen: canvas.getContext('2d', { alpha: false, desynchronized: true }), asm: blank(), dec: null, shown: null, waiting: false, count: 0, fps: 0, begun: now(), keyAsked: 0 };
  f.box = tile(f.name, canvas);
  f.box.append(knob(f));
  f.box.onclick = () => choose(id);
  feeds.set(id, f);
  return f;
}

function drop1(f) {
  feeds.delete(f.id);
  if (f.dec && f.dec.state !== 'closed') f.dec.close();
  f.dec = null;
  f.shown?.close();
  f.shown = null;
  if (f.voice) hush(f.voice);
  f.voice = null;
  f.box.remove();
}

function watch(w) {
  for (const f of [...feeds.values()]) if (!sees(w, f.id)) drop1(f);
  if (w !== NOBODY) for (const id of live()) if (sees(w, id)) feed(id);
  if (w === watching) return;
  watching = w;
  if (joined) ping();
}

// A própria tela, direto da captura, sem gastar internet.
let mirror = null;
function reflect() {
  if (!sharing) {
    if (mirror) { mirror.firstChild.srcObject = null; mirror.remove(); }
    mirror = null;
  } else if (!mirror) {
    const v = document.createElement('video');
    v.muted = v.autoplay = v.playsInline = true;
    v.srcObject = new MediaStream([out.track]);
    mirror = tile('Você', v);
  }
}

// Escolhe as colunas que deixam as imagens maiores.
function grid() {
  reflect();
  const box = $('grid'), tiles = [...feeds.values()].sort((a, b) => a.id - b.id).map(f => f.box);
  if (mirror && solo === null) tiles.push(mirror);
  if (tiles.length !== box.childElementCount || tiles.some((t, i) => t !== box.children[i])) box.replaceChildren(...tiles);
  if (mirror?.isConnected) mirror.firstChild.play().catch(() => {});
  const n = tiles.length, w = box.clientWidth, h = box.clientHeight;
  let best = 1, wide = 0;
  for (let c = 1; c <= n; c++) {
    const x = Math.min(w / c, h / Math.ceil(n / c) * 16 / 9);
    if (x > wide) { wide = x; best = c; }
  }
  box.style.gridTemplateColumns = `repeat(${best}, minmax(0, 1fr))`;
  box.style.gridTemplateRows = `repeat(${Math.ceil(n / best) || 1}, minmax(0, 1fr))`;
  box.hidden = !n;
  $('mute').hidden = !feeds.size;
  $('stats').hidden = !feeds.size;
  $('nerdy').hidden = !joined;
  $('mic').hidden = !joined || !canSpeak;
}
addEventListener('resize', () => { if (joined) grid(); });

function fragment(o, m, v) {
  let asm = o.asm;
  const frame = v.getUint32(2), idx = v.getUint16(6), count = v.getUint16(8);
  if (idx >= count || count > 4000 || (asm.next !== null && frame < asm.next)) return;
  if (asm.newest >= 0 && Math.abs(frame - asm.newest) > 120) asm = o.asm = blank();
  for (let f = asm.newest < 0 ? frame : asm.newest + 1; f < frame; f++) asm.frames.set(f, { parts: null, left: 1, since: now(), asked: 0 });
  asm.newest = Math.max(asm.newest, frame);
  let p = asm.frames.get(frame);
  if (!p) asm.frames.set(frame, p = { parts: null, left: 1, since: now(), asked: 0 });
  if (!p.parts) { p.parts = new Array(count); p.left = count; }
  if (count !== p.parts.length || p.parts[idx]) return;
  p.parts[idx] = m.subarray(HEAD);
  p.left--;
  p.key = (m[10] & 1) !== 0;
  if (p.left) return;
  // Um quadro-chave completo permite pular o que estiver travado antes dele.
  if (p.key && (asm.next === null || frame > asm.next)) {
    let stuck = asm.next === null;
    for (const [f, q] of asm.frames) if (f < frame && q.left) stuck = true;
    if (stuck) {
      for (const f of asm.frames.keys()) if (f < frame) asm.frames.delete(f);
      asm.next = frame;
    }
  }
  while (asm.next !== null) {
    const q = asm.frames.get(asm.next);
    if (!q || q.left) break;
    asm.frames.delete(asm.next++);
    decode(o, q);
  }
}

function repair(o) {
  const asm = o.asm;
  let first = Infinity;
  for (const f of asm.frames.keys()) first = Math.min(first, f);
  const head = asm.frames.get(first);
  if (asm.next !== null && head?.left && now() - head.since > 600) {
    asm.next = null;
    for (const [f, q] of asm.frames) if (!q.key) asm.frames.delete(f);
  }
  let coming = false, asked = 0;
  for (const [f, q] of asm.frames) {
    if (q.key && q.left && now() - q.since < 800) coming = true;
    if (!q.left || asked > 8 || (asm.next === null && !q.key)) continue;
    if (now() - q.since < (f === asm.newest ? 100 : 30) || now() - q.asked < Math.max(40, rtt * 1.3)) continue;
    q.asked = now();
    asked++;
    const miss = [];
    if (!q.parts) miss.push(0xffff);
    else for (let i = 0; i < q.parts.length && miss.length < 200; i++) if (!q.parts[i]) miss.push(i);
    const m = new Uint8Array(6 + miss.length * 2), v = new DataView(m.buffer);
    m[0] = 2; m[1] = o.id;
    v.setUint32(2, f);
    miss.forEach((x, i) => v.setUint16(6 + i * 2, x));
    total.asked += miss.length;
    send(m);
  }
  if (asm.next === null && !coming && now() - o.keyAsked > 400) {
    o.keyAsked = now();
    send(new Uint8Array([3, o.id]));
  }
}

function codecOf(d) {
  for (let i = 0; i + 6 < d.length && i < 400; i++) {
    if (d[i] === 0 && d[i + 1] === 0 && d[i + 2] === 1 && (d[i + 3] & 31) === 7) {
      return 'avc1.' + [d[i + 4], d[i + 5], d[i + 6]].map(x => x.toString(16).padStart(2, '0')).join('');
    }
  }
}

function lost(o) {
  if (o.dec && o.dec.state !== 'closed') o.dec.close();
  o.dec = null;
  o.asm.next = null;
}

function decode(o, q) {
  let size = 0;
  for (const p of q.parts) size += p.length;
  const data = new Uint8Array(size);
  let at = 0;
  for (const p of q.parts) { data.set(p, at); at += p.length; }
  if (!o.dec) {
    const codec = q.key && codecOf(data);
    if (!codec) return lost(o);
    const d = o.dec = new VideoDecoder({ output: f => (d === o.dec ? show(o, f) : f.close()), error: () => { if (d === o.dec) lost(o); } });
    o.codec = codec;
    d.configure({ codec, optimizeForLatency: true, hardwareAcceleration: 'no-preference' });
  }
  if (o.dec.decodeQueueSize > 12) return lost(o);
  try { o.dec.decode(new EncodedVideoChunk({ type: q.key ? 'key' : 'delta', timestamp: micros(), data })); } catch { lost(o); }
}

function show(o, f) {
  o.count++;
  o.shown?.close();
  o.shown = f;
  if (!o.waiting) { o.waiting = true; requestAnimationFrame(() => paint(o)); }
}

function paint(o) {
  o.waiting = false;
  const f = o.shown, c = o.canvas;
  if (!f) return;
  if (c.width !== f.displayWidth || c.height !== f.displayHeight) {
    c.width = f.displayWidth;
    c.height = f.displayHeight;
  }
  o.pen.drawImage(f, 0, 0);
  f.close();
  o.shown = null;
}

// estatísticas para nerds

const total = { got: 0, sent: 0, asked: 0 }, past = { got: [], sent: [], rtt: [] };
let measured = { got: 0, sent: 0, at: now() };

function stats() {
  for (const f of feeds.values()) {
    f.fps = Math.round(f.count * 1000 / (now() - f.begun));
    f.count = 0;
    f.begun = now();
  }
  const main = feeds.get(watching & ~MULTI), t = (now() - measured.at) / 1000;
  $('stats').textContent = `${main?.fps ?? 0} fps   ${Math.round(rtt)} ms`;
  const keep = (list, x) => { list.push(x); if (list.length > 40) list.shift(); };
  keep(past.got, (total.got - measured.got) * 8e-6 / t);
  keep(past.sent, (total.sent - measured.sent) * 8e-6 / t);
  keep(past.rtt, rtt);
  measured = { got: total.got, sent: total.sent, at: now() };
  if (!$('nerd').hidden) nerd();
}

function nerd() {
  const rows = [], mbps = l => `${(l.at(-1) ?? 0).toFixed(1)} Mbps`;
  for (const f of feeds.values()) rows.push(['Assistindo', `${f.name}, ${f.canvas.width}×${f.canvas.height} @ ${f.fps}`]);
  if (out) {
    rows.push(['Transmitindo', seen() && out.cfg ? `${out.cfg.width}×${out.cfg.height} @ ${out.fps}` : 'ninguém assistindo']);
    rows.push(['Meta de envio', `${(out.rate / 1e6).toFixed(1)} Mbps`]);
  }
  rows.push(['Janela', `${innerWidth}×${innerHeight}`]);
  rows.push(['Codecs', `${[...feeds.values()].find(f => f.codec)?.codec ?? out?.cfg?.codec ?? 'H.264'} / opus`]);
  rows.push(['Conexão', 'túnel (Cloudflare)']);
  rows.push(['Recebendo', mbps(past.got), past.got, '#ffdc65']);
  rows.push(['Enviando', mbps(past.sent), past.sent, '#ff418c']);
  rows.push(['Ida e volta', `${Math.round(rtt)} ms`, past.rtt, '#54dcd8']);
  rows.push(['Fila de envio', `${Math.round((ws?.bufferedAmount ?? 0) / 1024)} KB`]);
  rows.push(['Pedidas de novo', String(total.asked)]);
  $('facts').replaceChildren(...rows.flatMap(([name, value, list, color]) => {
    const a = document.createElement('dt'), b = document.createElement('dd');
    a.textContent = name;
    if (list) {
      const c = document.createElement('canvas'), p = c.getContext('2d'), top = Math.max(1, ...list);
      c.width = 120; c.height = 14;
      p.fillStyle = color;
      list.forEach((x, i) => { const h = Math.max(0.5, x / top * 14); p.fillRect(i * 3, 14 - h, 3, h); });
      b.append(c);
    }
    b.append(value);
    return [a, b];
  }));
}

function nerdy() {
  $('nerd').hidden = !$('nerd').hidden;
  $('nerdy').setAttribute('aria-pressed', !$('nerd').hidden);
  if (!$('nerd').hidden) nerd();
}

// som

let audio, volume, muted = false;

// Volume de cada pessoa, pelo apelido: continua valendo se ela sair e voltar.
const levels = new Map();
const levelOf = name => levels.get(name) ?? { at: 1, off: false };

// O navegador só libera som depois de um clique: aproveita o ENTRAR.
async function speaker() {
  if (audio) return audio.resume();
  try {
    audio = new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
    await audio.audioWorklet.addModule('/som.js');
    volume = new GainNode(audio, { gain: muted ? 0 : 1 });
    volume.connect(audio.destination);
  } catch { volume = null; }
}

// Voz aumentada não estoura: perto do máximo, sobe cada vez menos. A curva só
// aceita de -1 a 1, então o som entra nela dividido por LOUDEST.
const LOUDEST = 4, KNEE = 0.7;
const curve = Float32Array.from({ length: 8193 }, (_, i) => {
  const x = (i / 4096 - 1) * LOUDEST, a = Math.abs(x);
  return a <= KNEE ? x : Math.sign(x) * (KNEE + (1 - KNEE) * Math.tanh((a - KNEE) / (1 - KNEE)));
});

function voiceOf({ name, top }) {
  const node = new AudioWorkletNode(audio, 'som', { numberOfInputs: 0, outputChannelCount: [2] });
  const gain = new GainNode(audio);
  const o = { node, gain, heard: 0, dec: null, scale: top > 1 ? LOUDEST : 1 };
  if (top > 1) node.connect(gain).connect(new WaveShaperNode(audio, { curve })).connect(volume);
  else node.connect(gain).connect(volume);
  loud(o, name);
  return o;
}

// O ouvido não é linear: ao quadrado, metade da barra soa como metade.
function loud(o, name) {
  const l = levelOf(name);
  o.gain.gain.setTargetAtTime(l.off ? 0 : l.at * l.at / o.scale, audio.currentTime, 0.01);
}

function hush(o) {
  if (o.dec && o.dec.state !== 'closed') o.dec.close();
  o.node.port.postMessage('fim');
  o.node.disconnect();
  o.gain.disconnect();
}

function hear(f, m, v) {
  if (!volume || !window.AudioDecoder) return;
  const o = f.voice ??= voiceOf(f);
  const seq = v.getUint32(2), n = v.getUint16(6), now = m.subarray(8, 8 + n), before = m.subarray(8 + n);
  if (!n || (o.heard && seq <= o.heard)) return;
  if (!o.dec || o.dec.state === 'closed') {
    o.dec = new AudioDecoder({
      output: d => {
        const parts = [];
        for (let c = 0; c < Math.min(2, d.numberOfChannels); c++) {
          const a = new Float32Array(d.numberOfFrames);
          d.copyTo(a, { planeIndex: c, format: 'f32-planar' });
          parts.push(a);
        }
        d.close();
        o.node.port.postMessage(parts, parts.map(a => a.buffer));
      },
      error: () => {},
    });
    o.dec.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 });
  }
  const put = (data, at) => o.dec.decode(new EncodedAudioChunk({ type: 'key', timestamp: at * 10000, data }));
  // Perdeu um pacote: ele vem de carona no seguinte.
  if (o.heard && seq > o.heard + 1 && before.length) put(before, seq - 1);
  o.heard = seq;
  put(now, seq);
}

const icon = name => {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  const u = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  u.setAttribute('href', name);
  s.append(u);
  return s;
};

function knob(f) {
  const box = document.createElement('div'), b = document.createElement('button'), r = document.createElement('input');
  box.className = 'vol';
  Object.assign(r, { type: 'range', min: 0, max: (f.top ?? 1) * 100, ariaLabel: `Volume de ${f.name}` });
  b.ariaLabel = `Silenciar ${f.name}`;
  b.append(icon('#sound'));
  const show = () => {
    const l = levelOf(f.name), off = l.off || !l.at;
    r.value = off ? 0 : l.at * 100;
    r.title = `${r.value}%`;
    b.querySelector('use').setAttribute('href', off ? '#quiet' : '#sound');
    if (f.voice) loud(f.voice, f.name);
  };
  // Fica fácil voltar ao normal.
  r.oninput = () => { levels.set(f.name, { at: f.top && Math.abs(r.value - 100) < 6 ? 1 : r.value / 100, off: false }); show(); };
  b.onclick = () => { const l = levelOf(f.name), off = l.off || !l.at; levels.set(f.name, { at: l.at || 1, off: !off }); show(); };
  box.onclick = e => e.stopPropagation();
  box.append(b, r);
  show();
  return box;
}

$('mute').onclick = () => {
  muted = !muted;
  if (volume) volume.gain.value = muted ? 0 : 1;
  $('mute').querySelector('use').setAttribute('href', muted ? '#quiet' : '#sound');
  $('mute').lastElementChild.textContent = muted ? 'MUDO' : 'SOM';
};

// perfil: lembrado só se a pessoa quiser

const OUT = 0, TALKING = 1, MUTED = 2, PHOTO = 8000;
const cards = new Map();
let mine = null, binding = false;
try { mine = JSON.parse(localStorage.getItem('perfil')); } catch {}

function keep() {
  try { mine ? localStorage.setItem('perfil', JSON.stringify(mine)) : localStorage.removeItem('perfil'); } catch {}
}

function face(photo, name) {
  const f = document.createElement('span');
  f.className = 'face';
  portrait(f, photo, name);
  return f;
}

function portrait(f, photo, name) {
  f.style.backgroundImage = photo ? `url(${photo})` : '';
  f.textContent = photo ? '' : [...name][0] ?? '';
}

// Manda aos outros a própria foto e se está na conversa por voz.
function introduce() {
  const photo = mine?.photo ? Uint8Array.from(atob(mine.photo.split(',')[1]), c => c.charCodeAt(0)) : [];
  send(new Uint8Array([10, 0, voiceState(), ...photo]));
}

function profiled() {
  keep();
  document.querySelector('.mine').textContent = mine ? 'Perfil' : 'Lembrar de mim';
  if (mine) {
    portrait($('face'), mine.photo, mine.name);
    $('unpick').hidden = !mine.photo;
    $('adjust').hidden = !mine.photo || !kept;
    const hold = !!mine.key || binding;
    $('open').setAttribute('aria-pressed', !hold);
    $('hold').setAttribute('aria-pressed', hold);
    $('clean').setAttribute('aria-pressed', !mine.raw);
    $('bind').hidden = !hold;
    $('bind').textContent = binding ? 'Aperte uma tecla' : `Tecla: ${mine.key?.replace(/^Key|^Digit/, '')}`;
  }
  if (joined) { introduce(); draw(); }
}

function profile() {
  mine ??= { name: $('name').value.trim(), photo: '', key: '' };
  binding = false;
  $('voice').hidden = !joined || !canSpeak;
  profiled();
  $('card').showModal();
}

document.querySelector('.mine').onclick = profile;
$('done').onclick = () => $('card').close();
$('card').onclose = () => { binding = false; };
$('forget').onclick = () => { speak(false); mine = kept = null; profiled(); $('card').close(); grid(); };
$('pick').onclick = () => $('file').click();
$('unpick').onclick = () => { mine.photo = ''; kept = null; profiled(); };
$('open').onclick = () => { binding = false; mine.key = ''; profiled(); };
$('hold').onclick = () => { binding = !mine.key; profiled(); };
$('clean').onclick = async () => {
  mine.raw = !mine.raw;
  profiled();
  // O navegador só aplica a escolha ao abrir o microfone de novo.
  if (!mic) return;
  const { muted } = mic;
  await speak(false);
  await speak(true, muted);
};
$('bind').onclick = () => { binding = true; profiled(); };
// Que parte da foto aparece: o meio, em pontos dela, e a aproximação. Em 1, ela
// preenche o círculo.
const NEAREST = 6;
let kept = null, cut = null;
const fingers = new Map();
const spanOf = c => Math.min(c.img.width, c.img.height) / c.zoom;
const farthest = c => Math.min(c.img.width, c.img.height) / Math.max(c.img.width, c.img.height);

function drawCut(canvas, c) {
  const p = canvas.getContext('2d'), k = canvas.width / spanOf(c);
  p.fillStyle = '#241a37';
  p.fillRect(0, 0, canvas.width, canvas.width);
  p.imageSmoothingQuality = 'high';
  p.drawImage(c.img, canvas.width / 2 - c.x * k, canvas.width / 2 - c.y * k, c.img.width * k, c.img.height * k);
}

function settle() {
  cut.zoom = Math.max(farthest(cut), Math.min(NEAREST, cut.zoom));
  const half = spanOf(cut) / 2;
  const keep = (at, len) => (half * 2 >= len ? len / 2 : Math.max(half, Math.min(len - half, at)));
  cut.x = keep(cut.x, cut.img.width);
  cut.y = keep(cut.y, cut.img.height);
  drawCut($('cut'), cut);
}

function adjust(c) {
  cut = { ...c };
  settle();
  $('cropper').showModal();
}

// Um dedo ou o mouse arrasta. Com dois, a distância entre eles aproxima.
const pinch = () => {
  const [a, b] = [...fingers.values()];
  return { x: b ? (a[0] + b[0]) / 2 : a[0], y: b ? (a[1] + b[1]) / 2 : a[1], gap: b ? Math.hypot(a[0] - b[0], a[1] - b[1]) : 0 };
};
$('cut').onpointerdown = e => {
  if (fingers.size === 2) return;
  fingers.set(e.pointerId, [e.clientX, e.clientY]);
  $('cut').setPointerCapture(e.pointerId);
};
$('cut').onpointermove = e => {
  if (!fingers.has(e.pointerId)) return;
  const old = pinch();
  fingers.set(e.pointerId, [e.clientX, e.clientY]);
  const now = pinch(), k = spanOf(cut) / $('cut').clientWidth;
  cut.x -= (now.x - old.x) * k;
  cut.y -= (now.y - old.y) * k;
  if (old.gap && now.gap) cut.zoom *= now.gap / old.gap;
  settle();
};
$('cut').onpointerup = $('cut').onpointercancel = e => fingers.delete(e.pointerId);
$('cropper').onwheel = e => {
  const by = e.deltaY * (e.deltaMode ? 33 : 1);
  cut.zoom *= 1.12 ** (Math.max(-300, Math.min(300, -by)) / 100);
  settle();
};
$('face').onclick = () => (mine?.photo && kept ? adjust(kept) : $('file').click());
$('undo').onclick = () => $('cropper').close();
$('cropper').onclose = () => fingers.clear();
$('adjust').onclick = () => adjust(kept);
$('use').onclick = () => {
  const c = Object.assign(document.createElement('canvas'), { width: 160, height: 160 });
  drawCut(c, cut);
  let url;
  for (const q of [0.85, 0.7, 0.5, 0.3, 0.15, 0.05]) {
    url = c.toDataURL('image/jpeg', q);
    if (atob(url.split(',')[1]).length <= PHOTO) break;
  }
  kept = cut;
  mine.photo = url;
  $('cropper').close();
  profiled();
};
$('file').onchange = async () => {
  const file = $('file').files[0];
  $('file').value = '';
  if (!file) return;
  try {
    const img = await createImageBitmap(file);
    adjust({ img, zoom: 1, x: img.width / 2, y: img.height / 2 });
  } catch { say('Não consegui abrir essa foto'); }
};
if (mine) $('name').value = mine.name;

// conversa por voz: só entra quem quiser

const canSpeak = !!window.MediaStreamTrackProcessor && !!window.AudioEncoder && !!navigator.mediaDevices?.getUserMedia;
const speeches = new Map();
let mic = null, held = false;
const voiceState = () => (!mic ? OUT : mic.muted ? MUTED : TALKING);

function speechOf(id) {
  let o = speeches.get(id);
  if (!o) {
    const name = people.find(p => p.id === id)?.name ?? '';
    o = { name: `voz de ${name}`, top: 2, voice: null, at: -1e9 };
    o.knob = knob(o).lastChild;
    speeches.set(id, o);
  }
  return o;
}

function unspeech(id) {
  const o = speeches.get(id);
  if (o?.voice) hush(o.voice);
  speeches.delete(id);
}

async function speak(on, muted = false) {
  if (!on) {
    mic?.stream.getTracks().forEach(t => t.stop());
    if (!mic) return;
    mic = null;
    for (const id of [...speeches.keys()]) unspeech(id);
  } else {
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: !mine?.raw, noiseSuppression: !mine?.raw, autoGainControl: !mine?.raw, channelCount: 1 } });
    } catch { return say('Sem acesso ao microfone'); }
    if (!joined || mic) return stream.getTracks().forEach(t => t.stop());
    mic = { stream, muted, live: false, until: 0 };
    listen(mic).catch(() => { speak(false); say('Sem acesso ao microfone'); });
  }
  micro();
}

function micro() {
  const on = !!mic && !mic.muted;
  mic?.stream.getTracks().forEach(t => { t.enabled = on; });
  $('mic').setAttribute('aria-pressed', on);
  $('mic').querySelector('use').setAttribute('href', on ? '#micro' : '#nomic');
  $('mic').lastElementChild.textContent = !mic || on ? 'MICROFONE' : 'MUDO';
  $('voice').textContent = mic ? 'Sair da conversa' : 'Entrar na conversa';
  if (joined) { introduce(); draw(); }
}

async function listen(o) {
  const reader = new MediaStreamTrackProcessor({ track: o.stream.getAudioTracks()[0] }).readable.getReader();
  let enc, seq = Math.floor(Date.now() / 10) & 0x7fffffff, last = new Uint8Array(0);
  for (;;) {
    const { value: d, done } = await reader.read();
    if (done || o !== mic) { d?.close(); if (enc && enc.state !== 'closed') enc.close(); return; }
    try {
      const a = new Float32Array(d.numberOfFrames);
      d.copyTo(a, { planeIndex: 0, format: 'f32-planar' });
      const level = Math.sqrt(a.reduce((s, x) => s + x * x, 0) / a.length);
      if (mine?.key ? held : level > 0.006) o.until = now() + (mine?.key ? 100 : 400);
      o.live = !o.muted && now() < o.until;
      if (!o.live) continue;
      if (!enc) {
        enc = new AudioEncoder({
          output: c => {
            const part = new Uint8Array(c.byteLength);
            c.copyTo(part);
            const m = new Uint8Array(8 + part.length + last.length), v = new DataView(m.buffer);
            m[0] = 11; m[1] = me;
            v.setUint32(2, ++seq); v.setUint16(6, part.length);
            m.set(part, 8); m.set(last, 8 + part.length);
            last = part;
            if (o === mic && m.length < 1200) send(m);
          },
          error: () => {},
        });
        enc.configure({ codec: 'opus', sampleRate: d.sampleRate, numberOfChannels: d.numberOfChannels, bitrate: 40000, opus: { frameDuration: 10000, application: 'voip' } });
      }
      enc.encode(d);
    } finally { d.close(); }
  }
}

$('voice').onclick = () => speak(!mic);
$('mic').onclick = () => {
  if (!mine) return profile();
  if (!mic) return speak(true);
  mic.muted = !mic.muted;
  micro();
};
$('mic').oncontextmenu = e => { e.preventDefault(); profile(); };
addEventListener('keydown', e => {
  if (binding) {
    e.preventDefault();
    binding = false;
    if (e.code !== 'Escape') mine.key = e.code;
    profiled();
  } else if (mic && mine?.key === e.code) held = true;
}, true);
addEventListener('keyup', e => { if (mine?.key === e.code) held = false; });
addEventListener('blur', () => { held = false; });
setInterval(() => {
  for (const b of $('people').children) {
    const id = +b.dataset.id;
    b.classList.toggle('speaking', id === me ? !!mic?.live : now() - (speeches.get(id)?.at ?? -1e9) < 250);
  }
}, 100);
micro();
profiled();

// compartilhar

let out = null;
if (!window.MediaStreamTrackProcessor || !window.VideoEncoder || !navigator.mediaDevices?.getDisplayMedia) $('share').hidden = true;

async function share(on) {
  if (!on) {
    const o = out;
    out = null;
    sharing = false;
    if (o) {
      o.stream.getTracks().forEach(t => t.stop());
      if (o.enc?.state !== 'closed') o.enc?.close();
    }
  } else {
    let stream;
    try {
      stream = await navigator.mediaDevices.getDisplayMedia({
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, sampleRate: 48000, channelCount: 2, suppressLocalAudioPlayback: false, restrictOwnAudio: true },
        systemAudio: 'include', windowAudio: 'window', selfBrowserSurface: 'exclude', surfaceSwitching: 'include',
        video: { frameRate: { ideal: 120 }, width: { max: 1920 }, height: { max: 1080 } },
      });
    } catch { return; }
    const track = stream.getVideoTracks()[0];
    if (!joined) return stream.getTracks().forEach(t => t.stop());
    track.contentHint = 'motion';
    out = { track, stream, key: true, rate: 8e6, frame: Math.floor(Date.now() / 4) & 0x7fffffff, bytes: 0, cut: 0, enc: null, roof: MAX, fps: 60, seen: 0, mark: now() };
    sharing = true;
    track.onended = () => share(false);
    const mic = stream.getAudioTracks()[0];
    if (mic) talk(out, mic).catch(() => say('Sem som desta vez'));
    pump(out).catch(() => { if (out?.track === track) { share(false); say('Não consegui compartilhar'); } });
  }
  $('share').querySelector('use').setAttribute('href', sharing ? '#stop' : '#tv');
  $('share').lastElementChild.textContent = sharing ? 'PARAR' : 'COMPARTILHAR';
  $('share').setAttribute('aria-pressed', sharing);
  reflect();
  if (joined) { ping(); draw(); }
}

async function setup(o, w, h) {
  const base = { width: w, height: h, bitrate: o.rate, framerate: o.fps, latencyMode: 'realtime', bitrateMode: 'constant', avc: { format: 'annexb' } };
  for (const hardwareAcceleration of ['prefer-hardware', 'no-preference']) {
    for (const codec of ['avc1.640033', 'avc1.4d0033', 'avc1.42e033']) {
      const c = { ...base, codec, hardwareAcceleration };
      if ((await VideoEncoder.isConfigSupported(c).catch(() => null))?.supported) return c;
    }
  }
  throw new Error('sem codificador');
}

async function pump(o) {
  const reader = new MediaStreamTrackProcessor({ track: o.track, maxBufferSize: 1 }).readable.getReader();
  for (;;) {
    const { value: f, done } = await reader.read();
    if (done || o !== out) { f?.close(); return; }
    try {
      // Fila cheia: melhor pular um quadro que acumular atraso.
      if (!seen() || !ws || ws.bufferedAmount > o.rate / 8 * 0.15 || o.enc?.encodeQueueSize > 2) continue;
      const w = f.displayWidth & ~1, h = f.displayHeight & ~1;
      if (!o.enc || o.enc.state === 'closed' || o.cfg.width !== w || o.cfg.height !== h) {
        if (o.enc && o.enc.state !== 'closed') o.enc.close();
        o.cfg = await setup(o, w, h);
        if (o !== out) return;
        o.enc = new VideoEncoder({ output: c => { if (o === out) packet(o, c); }, error: () => { o.key = true; } });
        o.enc.configure(o.cfg);
        o.key = true;
      } else if (Math.abs(o.cfg.bitrate - o.rate) > o.cfg.bitrate * 0.08 || Math.abs(o.cfg.framerate - o.fps) > o.cfg.framerate * 0.2) {
        // Sem os quadros por segundo reais, o codificador gastaria só parte da taxa.
        o.cfg.bitrate = o.rate;
        o.cfg.framerate = o.fps;
        o.enc.configure(o.cfg);
      }
      o.seen++;
      if (now() - o.mark > 1000) {
        o.fps = Math.min(120, Math.max(24, Math.round(o.seen * 1000 / (now() - o.mark))));
        o.seen = 0;
        o.mark = now();
      }
      o.enc.encode(f, { keyFrame: o.key });
      o.key = false;
    } finally { f.close(); }
  }
}

// Som do que está sendo compartilhado: Opus de 10 em 10 ms, com o anterior de carona.
async function talk(o, track) {
  const reader = new MediaStreamTrackProcessor({ track }).readable.getReader();
  let enc, seq = Math.floor(Date.now() / 10) & 0x7fffffff, last = new Uint8Array(0);
  for (;;) {
    const { value: d, done } = await reader.read();
    if (done || o !== out) { d?.close(); if (enc && enc.state !== 'closed') enc.close(); return; }
    try {
      if (!seen()) continue;
      if (!enc) {
        enc = new AudioEncoder({
          output: c => {
            const now = new Uint8Array(c.byteLength);
            c.copyTo(now);
            const m = new Uint8Array(8 + now.length + last.length), v = new DataView(m.buffer);
            m[0] = 7; m[1] = me;
            v.setUint32(2, ++seq); v.setUint16(6, now.length);
            m.set(now, 8); m.set(last, 8 + now.length);
            last = now;
            if (o === out && m.length < 1200) send(m);
          },
          error: () => say('Sem som desta vez'),
        });
        enc.configure({ codec: 'opus', sampleRate: d.sampleRate, numberOfChannels: Math.min(2, d.numberOfChannels), bitrate: 160000, opus: { frameDuration: 10000, application: 'lowdelay' } });
      }
      enc.encode(d);
    } finally { d.close(); }
  }
}

function packet(o, c) {
  const data = new Uint8Array(c.byteLength);
  c.copyTo(data);
  const count = Math.ceil(data.length / CHUNK), frame = o.frame++;
  if (count > 4000) { o.key = true; return; }
  o.bytes += data.length;
  for (let i = 0; i < count; i++) {
    const d = data.subarray(i * CHUNK, (i + 1) * CHUNK), m = new Uint8Array(HEAD + d.length), v = new DataView(m.buffer);
    m[0] = 1; m[1] = me; m[10] = c.type === 'key' ? 1 : 0;
    v.setUint32(2, frame); v.setUint16(6, i); v.setUint16(8, count); v.setUint32(11, micros());
    m.set(d, HEAD);
    send(m);
  }
}

function adapt() {
  if (!out) return;
  const real = out.bytes * 8 * 5, bad = slow() || peerSlow, since = now() - out.cut;
  out.bytes = 0;
  if (bad && since > 500) { out.roof = out.rate * 0.9; out.rate *= 0.8; out.cut = now(); }
  else if (!bad && since > 1500 && real > out.rate / 2) out.rate += out.rate < out.roof || since > 30000 ? Math.max(200000, out.rate / 50) : 40000;
  out.rate = Math.min(MAX, Math.max(MIN, out.rate));
}

// conversa

const TEXT = 0, PICTURE = 1;
const GIF = /^https:\/\/(static2?\.klipy\.com|(media1?|c)\.tenor\.com|(media|i)\.giphy\.com|cdn\.discordapp\.com|media\.discordapp\.net)\/[^\s"'<>\\`]+$/;
const LINK = /^https:\/\/(tenor|klipy)\.com\/\S+$/;
let saidId = Math.floor(Math.random() * 1e9), wanted, link, typing;

function tell(kind, text = '') {
  const body = new TextEncoder().encode(text), m = new Uint8Array(7 + body.length);
  m[0] = 8; m[1] = me; m[6] = kind;
  new DataView(m.buffer).setUint32(2, ++saidId);
  m.set(body, 7);
  send(m);
}

function heed(from, kind, body) {
  const who = people.find(p => p.id === from)?.name ?? '?', mine = from === me, text = new TextDecoder().decode(body);
  if (kind === PICTURE ? !GIF.test(text) : kind !== TEXT) return;
  const make = () => {
    const line = document.createElement('div'), b = document.createElement('b');
    line.className = 'line' + (mine ? ' mine' : '');
    b.textContent = who;
    line.append(b, kind === PICTURE ? image(text) : withFaces(text));
    return line;
  };
  const box = $('lines');
  if ($('chat').hidden) {
    const t = make();
    $('toasts').append(t);
    if ($('toasts').childElementCount > 3) $('toasts').firstChild.remove();
    setTimeout(() => t.remove(), 7000);
  }
  box.append(make());
  if (box.childElementCount > 100) box.firstChild.remove();
  box.scrollTop = box.scrollHeight;
}

function image(url) {
  const i = new Image();
  i.referrerPolicy = 'no-referrer';
  i.alt = 'GIF';
  i.src = url;
  return i;
}

function tab(name) {
  for (const [button, box] of [['emoji', 'emojis'], ['gif', 'gifs']]) {
    const on = button === name && $(box).hidden;
    $(box).hidden = !on;
    $(button).setAttribute('aria-pressed', on);
  }
  $('lines').hidden = !$('gifs').hidden;
  $('lines').scrollTop = 1e9;
  if (!$('gifs').hidden) { $('seek').value = ''; $('seek').focus(); seek(''); }
}

function chatting(on) {
  $('chat').hidden = !on;
  $('room').classList.toggle('talking', on);
  $('talk').setAttribute('aria-pressed', on);
  tab();
  if (on) { $('toasts').replaceChildren(); $('msg').focus(); }
  grid();
}

function seek(q) {
  wanted = q;
  $('found').textContent = 'Procurando';
  send(new Uint8Array([9, ...new TextEncoder().encode(q)]));
}

function results(q, list) {
  if (link && q === link) {
    const s = link;
    link = null;
    return list.length ? tell(PICTURE, list[0]) : tell(TEXT, s);
  }
  if (q !== wanted) return;
  $('found').replaceChildren(...list.map(u => {
    const b = document.createElement('button'), i = image(u);
    i.loading = 'lazy';
    b.append(i);
    b.onclick = () => { tell(PICTURE, u); tab(); $('msg').focus(); };
    return b;
  }));
  if (!list.length) $('found').textContent = 'Nenhum GIF';
}

$('talk').onclick = () => chatting($('chat').hidden);
$('emoji').onclick = () => tab('emoji');
$('gif').onclick = () => tab('gif');
$('seek').oninput = () => { clearTimeout(typing); typing = setTimeout(() => seek($('seek').value.trim()), 400); };
$('msg').onkeydown = e => {
  if (e.key !== 'Enter' || e.isComposing) return;
  const s = $('msg').value.trim();
  if (!s) return;
  $('msg').value = '';
  tab();
  if (GIF.test(s)) tell(PICTURE, s);
  else if (LINK.test(s)) { link = s; send(new Uint8Array([9, ...new TextEncoder().encode(s)])); }
  else tell(TEXT, [...s].slice(0, 180).join(''));
};
$('chat').onkeydown = e => { if (e.key === 'Escape') { e.stopPropagation(); $('emojis').hidden && $('gifs').hidden ? chatting(false) : tab(); } };
function emoticon([code, label, png]) {
  const img = new Image(20, 20);
  img.className = 'msn';
  img.alt = code;
  img.title = label + ' ' + code;
  img.src = 'data:image/png;base64,' + png;
  return img;
}

// Só os atalhos conhecidos viram imagens. Links e texto continuam literais.
function withFaces(text) {
  const out = document.createDocumentFragment();
  let start = 0;
  for (const part of text.matchAll(/\S+/gu)) {
    const word = part[0];
    if (word.includes('://') || word.startsWith('www.')) continue;
    for (let i = 0; i < word.length;) {
      const face = msnFaces.find(([code]) => word.startsWith(code, i));
      if (!face) { i++; continue; }
      out.append(text.slice(start, part.index + i), emoticon(face));
      i += face[0].length;
      start = part.index + i;
    }
  }
  out.append(text.slice(start));
  return out;
}

$('emojis').replaceChildren(...msnFaces.map(face => {
  const [code] = face, b = document.createElement('button'), img = emoticon(face);
  b.title = img.title;
  b.setAttribute('aria-label', img.title);
  b.append(img);
  b.onclick = () => {
    const input = $('msg'), { value, selectionStart: a, selectionEnd: z } = input;
    if ([...value.slice(0, a) + code + value.slice(z)].length <= 180) input.setRangeText(code, a, z, 'end');
    input.focus();
  };
  return b;
}));

// janela

$('form').onsubmit = enter;
$('share').onclick = () => share(!sharing);
$('leave').onclick = () => { send(new Uint8Array([4])); fail(''); };
$('nerdy').onclick = $('unnerd').onclick = nerdy;
$('grid').ondblclick = () => (document.fullscreenElement ? document.exitFullscreen() : $('room').requestFullscreen());
let idle;
function wake() {
  $('room').classList.remove('idle');
  clearTimeout(idle);
  idle = setTimeout(() => $('room').classList.toggle('idle', !$('grid').hidden && $('chat').hidden), 2000);
}
for (const e of ['pointermove', 'pointerdown', 'keydown']) addEventListener(e, wake);
addEventListener('pagehide', () => { if (joined) send(new Uint8Array([4])); });
reset();
$('name').focus();
if (!key) say('Peça o link de novo');
