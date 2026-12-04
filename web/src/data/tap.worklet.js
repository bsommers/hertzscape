// AudioWorklet that taps the microphone and posts 1024-sample chunks to the main thread.
// Loaded by URL (not a blob) so it runs under a `script-src 'self'` CSP (Electron shell).
class HertzscapeTap extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(1024);
    this.n = 0;
  }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (ch) {
      for (let i = 0; i < ch.length; i++) {
        this.buf[this.n++] = ch[i];
        if (this.n === this.buf.length) {
          this.port.postMessage(this.buf.slice());
          this.n = 0;
        }
      }
    }
    return true;
  }
}
registerProcessor("hertzscape-tap", HertzscapeTap);
