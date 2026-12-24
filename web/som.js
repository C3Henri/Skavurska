// Toca o som que chega, com 40 ms de folga e ajuste fino de velocidade.
const SPARE = 1920;
class Som extends AudioWorkletProcessor {
  constructor() {
    super();
    this.clear();
    this.live = true;
    this.port.onmessage = e => {
      if (e.data === 'fim') { this.live = false; return; }
      this.parts.push(e.data);
      this.size += e.data[0].length;
      while (this.size > SPARE * 5 && this.parts.length > 1) this.drop();
    };
  }
  clear() { this.parts = []; this.size = 0; this.at = 0; this.on = false; }
  drop() { this.size -= this.parts.shift()[0].length; this.at = 0; }
  process(_, [out]) {
    if (!this.live) return false;
    if (!this.on && this.size < SPARE) return true;
    this.on = true;
    const step = 1 + Math.max(-0.01, Math.min(0.01, (this.size - this.at - SPARE) / SPARE * 0.005));
    for (let i = 0; i < out[0].length; i++) {
      let p = this.parts[0];
      while (p && this.at >= p[0].length) {
        this.at -= p[0].length;
        this.size -= p[0].length;
        this.parts.shift();
        p = this.parts[0];
      }
      if (!p) { this.clear(); return true; }
      const n = Math.floor(this.at), t = this.at - n, q = n + 1 < p[0].length ? p : this.parts[1], m = q === p ? n + 1 : 0;
      for (let c = 0; c < out.length; c++) {
        const k = Math.min(c, p.length - 1), a = p[k][n], b = q ? q[Math.min(c, q.length - 1)][m] : a;
        out[c][i] = a + (b - a) * t;
      }
      this.at += step;
    }
    return true;
  }
}
registerProcessor('som', Som);
