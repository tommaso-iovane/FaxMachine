// Effetti della webcam: sfondo sfocato o sostituito da un'immagine.
//
// La persona si separa dallo sfondo con il modello «selfie segmenter» di MediaPipe
// (`assets/vendor/mediapipe`, incluso nell'app e scaricato solo quando serve). Ogni
// fotogramma della camera si compone su un canvas:
//   1. lo sfondo: il fotogramma sfocato, oppure l'immagine scelta;
//   2. sopra, la persona: il fotogramma ritagliato con la maschera di segmentazione.
// Il canvas diventa una nuova traccia video (`captureStream`), che LiveKit pubblica al
// posto di quella della camera tramite `LocalVideoTrack.setProcessor`.
//
// Preferenze (in `fax-call-prefs`, gestite da call.js):
//   bgEffect: "none" | "blur" | "image"
//   bgImage:  data URL JPEG dell'immagine di sfondo (ridotta a 1280 px)
(function () {
  // URL della cartella mediapipe, impostato da main.rs prima di questo script.
  const base = () => window.FAX_MEDIAPIPE_BASE;

  // La segmentazione lavora su un'immagine piccola: è molto più veloce e la maschera,
  // ingrandita e ammorbidita, basta per i bordi.
  const SEG_W = 256, SEG_H = 144;
  const FPS = 30;

  let segmenterPromise = null;
  function loadSegmenter() {
    if (!segmenterPromise) {
      segmenterPromise = (async () => {
        if (!base()) throw new Error("effetti non disponibili");
        const vision = await import(base() + "/vision_bundle.mjs");
        const fileset = await vision.FilesetResolver.forVisionTasks(base() + "/wasm");
        const opts = (delegate) => ({
          baseOptions: { modelAssetPath: base() + "/selfie_segmenter.tflite", delegate },
          runningMode: "VIDEO",
          outputCategoryMask: false,
          outputConfidenceMasks: true,
        });
        // La GPU (WebGL) è molto più veloce, ma non c'è ovunque.
        try {
          return await vision.ImageSegmenter.createFromOptions(fileset, opts("GPU"));
        } catch (e) {
          console.warn("faxEffects: GPU non disponibile, uso la CPU", e);
          return await vision.ImageSegmenter.createFromOptions(fileset, opts("CPU"));
        }
      })().catch((e) => { segmenterPromise = null; throw e; });
    }
    return segmenterPromise;
  }

  function loadImage(src) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      img.onload = () => resolve(img);
      img.onerror = () => reject(new Error("immagine di sfondo non valida"));
      img.src = src;
    });
  }

  // Disegna `img` in modo che copra tutto il canvas (come `object-fit: cover`).
  function drawCover(ctx, img, w, h) {
    const iw = img.naturalWidth || img.width, ih = img.naturalHeight || img.height;
    const s = Math.max(w / iw, h / ih);
    const dw = iw * s, dh = ih * s;
    ctx.drawImage(img, (w - dw) / 2, (h - dh) / 2, dw, dh);
  }

  // Avvia l'elaborazione di `track` (MediaStreamTrack della camera) e restituisce
  // { track: traccia elaborata, stop() }.
  async function process(track, effect, imageSrc) {
    const segmenter = await loadSegmenter();
    const bg = effect === "image" && imageSrc ? await loadImage(imageSrc) : null;
    const settings = track.getSettings ? track.getSettings() : {};
    const W = settings.width || 1280, H = settings.height || 720;

    const video = document.createElement("video");
    video.muted = true;
    video.playsInline = true;
    video.srcObject = new MediaStream([track]);
    await video.play();

    const out = document.createElement("canvas");
    out.width = W; out.height = H;
    const ctx = out.getContext("2d");
    const person = document.createElement("canvas");
    person.width = W; person.height = H;
    const pctx = person.getContext("2d");
    const small = document.createElement("canvas");
    small.width = SEG_W; small.height = SEG_H;
    const sctx = small.getContext("2d", { willReadFrequently: true });
    const maskCanvas = document.createElement("canvas");
    maskCanvas.width = SEG_W; maskCanvas.height = SEG_H;
    const mctx = maskCanvas.getContext("2d");
    const maskData = mctx.createImageData(SEG_W, SEG_H);

    let stopped = false;
    let timer = null;
    let lastTs = 0;
    function frame() {
      if (stopped) return;
      if (video.readyState >= 2) {
        try {
          sctx.drawImage(video, 0, 0, SEG_W, SEG_H);
          // I timestamp devono crescere, anche se due fotogrammi cadono nello stesso ms.
          const ts = Math.max(performance.now(), lastTs + 1);
          lastTs = ts;
          const res = segmenter.segmentForVideo(small, ts);
          const mask = res.confidenceMasks && res.confidenceMasks[0];
          if (mask) {
            const conf = mask.getAsFloat32Array();
            const d = maskData.data;
            for (let i = 0; i < conf.length; i++) d[i * 4 + 3] = conf[i] * 255;
            mctx.putImageData(maskData, 0, 0);
            mask.close();
          }
          if (res.close) res.close();

          // 1. sfondo
          if (bg) {
            drawCover(ctx, bg, W, H);
          } else {
            ctx.filter = "blur(14px)";
            ctx.drawImage(video, 0, 0, W, H);
            ctx.filter = "none";
          }
          // 2. persona: fotogramma ritagliato con la maschera (bordi ammorbiditi)
          pctx.globalCompositeOperation = "copy";
          pctx.filter = "blur(4px)";
          pctx.drawImage(maskCanvas, 0, 0, W, H);
          pctx.filter = "none";
          pctx.globalCompositeOperation = "source-in";
          pctx.drawImage(video, 0, 0, W, H);
          ctx.drawImage(person, 0, 0);
        } catch (e) {
          console.warn("faxEffects: fotogramma", e);
        }
      }
      schedule();
    }
    // requestVideoFrameCallback segue i fotogrammi veri della camera; senza, un timer.
    function schedule() {
      if (stopped) return;
      if (video.requestVideoFrameCallback) video.requestVideoFrameCallback(frame);
      else timer = setTimeout(frame, 1000 / FPS);
    }
    schedule();

    const outTrack = out.captureStream(FPS).getVideoTracks()[0];
    return {
      track: outTrack,
      stop() {
        stopped = true;
        if (timer) clearTimeout(timer);
        outTrack.stop();
        video.srcObject = null;
      },
    };
  }

  // Processore per `LocalVideoTrack.setProcessor` di livekit-client.
  function processor(effect, imageSrc) {
    let running = null;
    return {
      name: "fax-background-" + effect,
      processedTrack: undefined,
      async init(opts) {
        running = await process(opts.track, effect, imageSrc);
        this.processedTrack = running.track;
      },
      async restart(opts) {
        await this.destroy();
        await this.init(opts);
      },
      async destroy() {
        if (running) running.stop();
        running = null;
        this.processedTrack = undefined;
      },
    };
  }

  // Anteprima nelle Impostazioni: camera con l'effetto in `videoEl`. Restituisce una
  // funzione che la ferma (e spegne la camera).
  async function preview(videoEl, effect, imageSrc, deviceId) {
    const stream = await navigator.mediaDevices.getUserMedia({
      video: deviceId ? { deviceId, width: 1280, height: 720 } : { width: 1280, height: 720 },
    });
    const cam = stream.getVideoTracks()[0];
    let running = null;
    try {
      running = effect === "none" ? null : await process(cam, effect, imageSrc);
    } catch (e) {
      cam.stop();
      throw e;
    }
    videoEl.srcObject = new MediaStream([running ? running.track : cam]);
    videoEl.muted = true;
    await videoEl.play().catch(() => {});
    return () => {
      if (running) running.stop();
      cam.stop();
      videoEl.srcObject = null;
    };
  }

  // Riduce un'immagine scelta dall'utente a un data URL JPEG (lato lungo 1280 px), da
  // salvare nelle preferenze.
  async function shrinkImage(file) {
    const own = typeof file !== "string";
    const url = own ? URL.createObjectURL(file) : file;
    try {
      const img = await loadImage(url);
      const s = Math.min(1, 1280 / Math.max(img.naturalWidth, img.naturalHeight));
      const c = document.createElement("canvas");
      c.width = Math.round(img.naturalWidth * s);
      c.height = Math.round(img.naturalHeight * s);
      c.getContext("2d").drawImage(img, 0, 0, c.width, c.height);
      return c.toDataURL("image/jpeg", 0.85);
    } finally {
      if (own) URL.revokeObjectURL(url);
    }
  }

  // Gli effetti richiedono canvas.captureStream (assente in alcune webview).
  function supported() {
    return typeof HTMLCanvasElement !== "undefined" &&
      !!HTMLCanvasElement.prototype.captureStream && !!base();
  }

  window.faxEffects = { processor, preview, shrinkImage, supported, loadSegmenter };
})();
