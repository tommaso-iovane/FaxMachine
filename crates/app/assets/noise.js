// Rimozione del rumore di fondo del microfono (opzionale, «noiseFilter» nelle preferenze).
//
// Più forte della riduzione del rumore del browser (WebRTC), che attenua solo i rumori
// costanti: due reti neurali piccole che girano in un AudioWorklet, in locale.
//   "rnnoise": RNNoise (xiph), leggerissima, toglie ventole, tastiera e brusio;
//   "gtcrn":   GTCRN, più recente e più pulita sulla voce, un po' più pesante.
// I file stanno in `assets/vendor/noise` (npm `@sapphi-red/web-noise-suppressor`) e si
// scaricano solo quando il filtro serve.
//
// Il microfono passa per: sorgente → worklet → MediaStreamDestination, la cui traccia
// LiveKit pubblica al posto di quella del microfono (`LocalAudioTrack.setProcessor`).
(function () {
  // URL della cartella vendor/noise, impostato da main.rs prima di questo script.
  const base = () => window.FAX_NOISE_BASE;

  const KINDS = {
    rnnoise: { worklet: "rnnoise-worklet.js", id: "@sapphi-red/web-noise-suppressor/rnnoise" },
    gtcrn: { worklet: "gtcrn-worklet.js", id: "@sapphi-red/web-noise-suppressor/gtcrn" },
  };

  // Supporto di WebAssembly SIMD (stesso controllo di `wasm-feature-detect`).
  function simd() {
    try {
      return WebAssembly.validate(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1,
        123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15, 253, 98, 11]));
    } catch (_) { return false; }
  }

  // Il wasm si scarica una volta sola per tipo.
  const wasm = {};
  function loadWasm(kind) {
    if (!wasm[kind]) {
      const file = kind === "gtcrn" ? "gtcrn.wasm" : simd() ? "rnnoise_simd.wasm" : "rnnoise.wasm";
      wasm[kind] = fetch(base() + "/" + file)
        .then((r) => { if (!r.ok) throw new Error("HTTP " + r.status); return r.arrayBuffer(); })
        .catch((e) => { delete wasm[kind]; throw e; });
    }
    return wasm[kind];
  }

  // Il modulo del worklet va aggiunto a ogni AudioContext.
  const modules = new WeakMap();
  function addModule(ctx, kind) {
    let m = modules.get(ctx);
    if (!m) { m = {}; modules.set(ctx, m); }
    if (!m[kind]) {
      m[kind] = ctx.audioWorklet.addModule(base() + "/" + KINDS[kind].worklet)
        .catch((e) => { delete m[kind]; throw e; });
    }
    return m[kind];
  }

  // Un solo AudioContext a 48 kHz (la frequenza che entrambi i modelli si aspettano).
  let shared = null;
  function context() {
    if (!shared || shared.state === "closed") {
      const AC = window.AudioContext || window.webkitAudioContext;
      shared = new AC({ sampleRate: 48000, latencyHint: "interactive" });
    }
    return shared;
  }

  // Collega `track` al filtro: restituisce la traccia filtrata e la funzione che smonta.
  async function filter(ctx, track, kind) {
    const k = KINDS[kind];
    if (!k) throw new Error("filtro sconosciuto: " + kind);
    const [bin] = await Promise.all([loadWasm(kind), addModule(ctx, kind)]);
    if (ctx.state === "suspended") await ctx.resume().catch(() => {});
    const src = ctx.createMediaStreamSource(new MediaStream([track]));
    // Il worklet copia il wasm: lo stesso ArrayBuffer si può riusare.
    const node = new AudioWorkletNode(ctx, k.id, {
      processorOptions: { maxChannels: 1, wasmBinary: bin.slice(0) },
      channelCount: 1, channelCountMode: "explicit",
    });
    const dest = ctx.createMediaStreamDestination();
    src.connect(node);
    node.connect(dest);
    const out = dest.stream.getAudioTracks()[0];
    return {
      track: out,
      stop() {
        try { src.disconnect(); } catch (_) {}
        try { node.disconnect(); } catch (_) {}
        try { node.port.postMessage("destroy"); } catch (_) {}
        out.stop();
      },
    };
  }

  // Processore per `LocalAudioTrack.setProcessor` di LiveKit.
  function processor(kind) {
    let running = null;
    const p = {
      name: "fax-noise-" + kind,
      processedTrack: undefined,
      async init(opts) {
        running = await filter(opts.audioContext || context(), opts.track, kind);
        p.processedTrack = running.track;
      },
      // Cambio di microfono: si ricollega la nuova traccia.
      async restart(opts) {
        await p.destroy();
        await p.init(opts);
      },
      async destroy() {
        if (running) running.stop();
        running = null;
      },
    };
    return p;
  }

  // AudioWorklet e WebAssembly ci sono quasi ovunque, ma non nelle webview più vecchie.
  function supported() {
    return !!base() && typeof AudioWorkletNode !== "undefined" &&
      typeof WebAssembly === "object" && !!(window.AudioContext || window.webkitAudioContext);
  }

  window.faxNoise = { processor, filter, context, supported, kinds: Object.keys(KINDS) };
})();
