/* Wingsuit AudioWorklet processor: low-latency off-main-thread PCM capture.
 * Runs strictly inside the WebAudio rendering thread so animations, layout,
 * and IPC never cause microphone buffer underruns or jank.
 */
class WingsuitPcmProcessor extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const opts = (options && options.processorOptions) || {};
    this.chunkSize = Math.max(256, Math.min(8192, Number(opts.chunkSize) || 2048));
    this.buffer = new Float32Array(this.chunkSize);
    this.offset = 0;
    this.stopped = false;
    this.port.onmessage = (e) => {
      if (e.data && e.data.cmd === "stop") {
        this.stopped = true;
      }
    };
  }

  process(inputs) {
    if (this.stopped) return false;
    const input = inputs[0];
    if (!input || !input[0] || input[0].length === 0) return true;
    const ch = input[0];
    let i = 0;
    while (i < ch.length) {
      const copyLen = Math.min(ch.length - i, this.chunkSize - this.offset);
      this.buffer.set(ch.subarray(i, i + copyLen), this.offset);
      this.offset += copyLen;
      i += copyLen;
      if (this.offset >= this.chunkSize) {
        let sum = 0;
        for (let j = 0; j < this.chunkSize; j++) {
          const s = this.buffer[j];
          sum += s * s;
        }
        const rms = Math.sqrt(sum / this.chunkSize);
        const out = this.buffer;
        this.port.postMessage({ samples: out, rms, sampleRate }, [out.buffer]);
        this.buffer = new Float32Array(this.chunkSize);
        this.offset = 0;
      }
    }
    return true;
  }
}

registerProcessor("wingsuit-pcm-processor", WingsuitPcmProcessor);
