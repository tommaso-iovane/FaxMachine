// Bridge tra l'app Dioxus e livekit-client (SFU LiveKit).
//
// La chiamata vive indipendentemente dalla pagina: lo «stage» (griglia dei
// video) è un elemento posseduto da questo script, che viene agganciato al
// segnaposto della vista chiamata quando è visibile (`mount`) e parcheggiato
// in un contenitore nascosto quando l'utente naviga altrove (`unmount`).
// L'audio è sempre in un contenitore separato, quindi si continua a sentire.
//
// Lo stato (partecipanti, microfono, mani alzate…) viene inviato all'app con
// `subscribe(cb)` a ogni cambiamento.
(function () {
  // URL della copia inclusa nell'app (impostato da main.rs, versione fissa). Si legge al
  // momento del caricamento: lo script inline potrebbe arrivare dopo questo file.
  const lkSrc = () => window.FAX_LIVEKIT_SRC;

  let lkLoading = null;
  function loadLiveKit() {
    if (window.LivekitClient) return Promise.resolve(window.LivekitClient);
    if (!lkLoading) {
      lkLoading = new Promise((resolve, reject) => {
        if (!lkSrc()) { lkLoading = null; reject(new Error("livekit-client non disponibile")); return; }
        const s = document.createElement("script");
        s.src = lkSrc();
        s.onload = () => resolve(window.LivekitClient);
        s.onerror = () => { lkLoading = null; reject(new Error("impossibile caricare livekit-client")); };
        document.head.appendChild(s);
      });
    }
    return lkLoading;
  }

  // ---------- icone (tracciati Lucide, ISC) ----------
  const ICONS = {
    micOff: '<path d="m2 2 20 20"/><path d="M18.89 13.23A7.12 7.12 0 0 0 19 12v-2"/><path d="M5 10v2a7 7 0 0 0 12 5"/><path d="M15 9.34V5a3 3 0 0 0-5.68-1.33"/><path d="M9 9v3a3 3 0 0 0 5.12 2.12"/><path d="M12 19v3"/>',
    hand: '<path d="M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2"/><path d="M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2"/><path d="M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15"/>',
    expand: '<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/>',
    shrink: '<path d="m14 10 7-7"/><path d="M20 10h-6V4"/><path d="m3 21 7-7"/><path d="M4 14h6v6"/>',
    pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
    grid: '<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>',
    screen: '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>',
    volume: '<path d="M11 4.7a.7.7 0 0 0-1.2-.5L6.4 7.6A1.4 1.4 0 0 1 5.4 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.4a1.4 1.4 0 0 1 1 .4l3.4 3.4a.7.7 0 0 0 1.2-.5z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.4 18.4a9 9 0 0 0 0-12.8"/>',
  };
  function icon(name) {
    return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" ' +
      'stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + ICONS[name] + "</svg>";
  }

  // ---------- utilità ----------
  // L'utente si ricava dall'identità, firmata dal backend nel token. Il nome no: chi ha
  // `canUpdateOwnMetadata` (serve per la mano alzata) può cambiarselo e fingersi un altro.
  function mxid(p) { return ((p && p.identity) || "").split("|")[0]; }
  function shortName(id) { return id.replace(/^@/, "").split(":")[0]; }
  // Stessa tinta e iniziali degli avatar Rust (ui/icons.rs).
  function hue(s) {
    let h = 2166136261;
    for (const b of new TextEncoder().encode(s)) h = Math.imul(h ^ b, 16777619) >>> 0;
    return h % 360;
  }
  function initials(name) {
    const words = shortName(name).split(/[\s._-]+/).filter(Boolean);
    if (!words.length) return "?";
    const s = words.length === 1 ? [...words[0]].slice(0, 2).join("")
      : [...words[0]][0] + [...words[words.length - 1]][0];
    return s.toUpperCase();
  }

  // ---------- stato ----------
  let room = null;
  // Chiamata nativa (desktop Linux): lo stato arriva da Rust con `nativeState`,
  // i video sono flussi MJPEG locali mostrati in <img>.
  let nat = null;
  let listener = null;
  let status = "idle";
  let pin = null;              // chiave del riquadro in evidenza, "grid" per forzare la griglia
  let knownScreens = new Set();
  // Condivisioni schermo mostrate insieme nell'area principale.
  const MAX_SIDE_BY_SIDE = 4;
  let stage = null, gridBox = null, mainBox = null, strip = null, parking = null, audioHost = null;
  const tiles = new Map();     // chiave → { el, video, track, sentW, ar }
  // Riquadro ingrandito a tutta finestra quando la Fullscreen API manca o non regge
  // (WebView di Android: entra e ne esce subito).
  let maxed = null;
  let fsWant = null, fsAt = 0;
  let aspectTimer = null;
  let renderQueued = false;
  let resizeObs = null;
  let tileObs = null;          // misura dei riquadri (flussi MJPEG nativi)
  let pingTimer = null;
  let lastRtt = 0;
  // Alta qualità (1080p, più banda) della camera e della condivisione schermo: scelta
  // per la sola chiamata in corso, spenta a ogni ingresso.
  let hd = { cam: false, screen: false };
  // Audio della chiamata spento (non si sente nessuno): anche questo vale per la sola
  // chiamata in corso. Nelle chiamate native lo dice Rust.
  let deaf = false;
  function isDeaf() { return nat ? !!nat.deaf : deaf; }

  function ensureDom() {
    if (stage) return;
    parking = document.createElement("div");
    parking.id = "fax-call-parking";
    parking.style.display = "none";
    audioHost = document.createElement("div");
    audioHost.id = "fax-call-audio";
    audioHost.style.display = "none";
    document.body.append(parking, audioHost);

    stage = document.createElement("div");
    stage.className = "call-stage";
    gridBox = document.createElement("div");
    gridBox.className = "stage-grid";
    mainBox = document.createElement("div");
    mainBox.className = "stage-main";
    strip = document.createElement("div");
    strip.className = "stage-strip";
    stage.append(gridBox, mainBox, strip);
    parking.appendChild(stage);
    if (window.ResizeObserver) {
      resizeObs = new ResizeObserver(() => layoutGrid());
      resizeObs.observe(stage);
      tileObs = new ResizeObserver((entries) => {
        for (const e of entries) { const t = tiles.get(e.target.dataset.key); if (t) reportSize(t); }
      });
    }
  }

  // La griglia è parcheggiata (vista della chiamata non visibile)?
  function parked() { return !stage || stage.parentElement === parking; }

  // ---------- flussi MJPEG nativi ----------
  // Ogni <img> tiene aperta una connessione e la webview decodifica ogni fotogramma:
  // a griglia nascosta i flussi si staccano, e a Rust si comunica la misura del
  // riquadro, così i JPEG arrivano già della grandezza giusta (molta meno CPU).
  function sizeUrl(url, w) { return url.replace("/v/", "/s/") + "/" + w; }

  function reportSize(t) {
    if (typeof t.track !== "string" || parked()) return;
    const px = t.el.clientWidth * (window.devicePixelRatio || 1);
    if (!px) return;
    // A gradini di 160 px: niente richieste a ogni pixel di ridimensionamento.
    const w = Math.min(1920, Math.max(160, Math.ceil(px / 160) * 160));
    if (w === t.sentW) return;
    t.sentW = w;
    fetch(sizeUrl(t.track, w), { mode: "no-cors", cache: "no-store" }).catch(() => {});
  }

  function pauseStreams() {
    for (const t of tiles.values()) {
      if (t.video && t.video.tagName === "IMG" && t.video.getAttribute("src")) {
        t.video.removeAttribute("src");
      }
    }
  }

  function resumeStreams() {
    for (const t of tiles.values()) {
      if (typeof t.track === "string" && t.video && !t.video.getAttribute("src")) {
        t.sentW = 0;
        reportSize(t);
        t.video.src = t.track;
      }
    }
  }

  function participants() {
    if (!room) return [];
    return [room.localParticipant, ...room.remoteParticipants.values()];
  }

  function handOf(p) {
    const v = p.attributes && p.attributes.hand;
    return v ? Number(v) || 1 : 0;
  }

  // Attributo `hd` del partecipante: "cam", "screen" o "cam,screen".
  function hdOf(p, what) {
    const v = (p.attributes && p.attributes.hd) || "";
    return v.split(",").includes(what);
  }

  // Ping del canale di segnalazione (proprietà interna di livekit-client, se c'è).
  function rtt() {
    try { return Math.round((room && room.engine && room.engine.client && room.engine.client.rtt) || 0); } catch (_) { return 0; }
  }

  function snapshot() {
    const lp = room && room.localParticipant;
    const q = lp && lp.connectionQuality;
    return {
      status,
      quality: q && q !== "unknown" ? q : "",
      rtt: rtt(),
      mic: !!(lp && lp.isMicrophoneEnabled),
      cam: !!(lp && lp.isCameraEnabled),
      screen: !!(lp && lp.isScreenShareEnabled),
      hand: !!(lp && handOf(lp)),
      deaf,
      hd_cam: hd.cam,
      hd_screen: hd.screen,
      participants: participants().map((p) => ({
        id: p.identity,
        user: mxid(p),
        name: shortName(mxid(p)),
        local: p === lp,
        mic: !!p.isMicrophoneEnabled,
        cam: !!p.isCameraEnabled,
        screen: !!p.isScreenShareEnabled,
        speaking: speakingOf(p),
        hand: handOf(p),
        hd_cam: hdOf(p, "cam"),
        hd_screen: hdOf(p, "screen"),
      })),
    };
  }

  function emit() {
    if (listener) {
      try { listener(snapshot()); } catch (e) { console.warn("faxCall: listener", e); }
    }
  }

  function changed() {
    if (renderQueued) return;
    renderQueued = true;
    // setTimeout e non requestAnimationFrame: deve funzionare anche a scheda nascosta.
    setTimeout(() => { renderQueued = false; render(); emit(); }, 0);
  }

  // ---------- chi parla ----------
  // Il server segnala chi parla con qualche centinaio di ms di ritardo: come Discord si
  // misura il volume in locale (Web Audio) su ogni microfono, proprio e degli altri.
  const SPEAK_RMS = 0.02;      // soglia del volume (RMS, 0..1)
  const SPEAK_HOLD_MS = 400;   // si resta «in voce» per così tanto dopo l'ultimo picco
  let audioCtx = null;
  const meters = new Map();    // identità → { track, src, an, buf, loudAt, on }
  let meterTimer = null;

  function speakingOf(p) {
    const m = meters.get(p.identity);
    return m ? m.on : !!p.isSpeaking;
  }

  function syncMeters() {
    const want = new Map();
    if (room) {
      const S = LivekitClient.Track.Source;
      for (const p of participants()) {
        const pub = p.getTrackPublication(S.Microphone);
        const t = pub && pub.track && !pub.isMuted && pub.track.mediaStreamTrack;
        if (t && t.readyState === "live") want.set(p.identity, t);
      }
    }
    for (const [id, m] of meters) {
      if (want.get(id) !== m.track) { try { m.src.disconnect(); } catch (_) {} meters.delete(id); }
    }
    if (want.size && !audioCtx) {
      try { audioCtx = new (window.AudioContext || window.webkitAudioContext)(); } catch (_) { return; }
    }
    if (!audioCtx) return;
    if (audioCtx.state === "suspended") audioCtx.resume().catch(() => {});
    for (const [id, t] of want) {
      if (meters.has(id)) continue;
      try {
        const src = audioCtx.createMediaStreamSource(new MediaStream([t]));
        const an = audioCtx.createAnalyser();
        an.fftSize = 1024;
        src.connect(an);
        meters.set(id, { track: t, src, an, buf: new Float32Array(an.fftSize), loudAt: 0, on: false });
      } catch (e) { console.warn("faxCall: misura del volume", e); }
    }
    if (meters.size && !meterTimer) meterTimer = setInterval(tickMeters, 80);
    if (!meters.size && meterTimer) { clearInterval(meterTimer); meterTimer = null; }
  }

  function tickMeters() {
    const now = performance.now();
    let flip = false;
    for (const m of meters.values()) {
      m.an.getFloatTimeDomainData(m.buf);
      let sum = 0;
      for (const v of m.buf) sum += v * v;
      if (Math.sqrt(sum / m.buf.length) > SPEAK_RMS) m.loudAt = now;
      const on = now - m.loudAt < SPEAK_HOLD_MS;
      if (on !== m.on) { m.on = on; flip = true; }
    }
    if (flip) changed();
  }

  function stopMeters() {
    for (const m of meters.values()) { try { m.src.disconnect(); } catch (_) {} }
    meters.clear();
    if (meterTimer) { clearInterval(meterTimer); meterTimer = null; }
    if (audioCtx) { audioCtx.close().catch(() => {}); audioCtx = null; }
  }

  // ---------- riquadri ----------
  function videoTrack(p, source) {
    const pub = p.getTrackPublication(source);
    if (!pub || !pub.track || pub.isMuted) return null;
    return pub.track;
  }

  // ---------- schermo intero ----------
  function fsElement() { return document.fullscreenElement || document.webkitFullscreenElement || null; }
  function isFull(el) { return fsElement() === el || maxed === el; }
  function maximize(el) {
    if (maxed && maxed !== el) maxed.classList.remove("maximized");
    maxed = el;
    el.classList.add("maximized");
    syncFull();
  }
  // Riquadro a schermo intero (vero o a tutta finestra): classe `full`, pulsante «Esci» e
  // pulsanti mostrati dal movimento del mouse invece che da `:hover`, che in alcune webview
  // (WebKitGTK, WebView2) non si aggiorna sull'elemento a schermo intero e li lasciava
  // invisibili. Dopo FULL_IDLE_MS senza movimento si nascondono, insieme al puntatore.
  const FULL_IDLE_MS = 2500;
  let fullIdleTimer = null;
  function fullTile() {
    for (const t of tiles.values()) if (isFull(t.el)) return t.el;
    return null;
  }
  function syncFull() {
    for (const t of tiles.values()) {
      const on = isFull(t.el);
      if (t.el.classList.contains("full") === on) continue;
      t.el.classList.toggle("full", on);
      const btn = t.el.querySelector('[data-act="full"]');
      if (btn) {
        btn.title = on ? "Esci dallo schermo intero" : "Schermo intero";
        btn.innerHTML = icon(on ? "shrink" : "expand");
      }
    }
    fullActivity();
  }
  function fullActivity() {
    clearTimeout(fullIdleTimer);
    fullIdleTimer = null;
    const el = fullTile();
    for (const t of tiles.values()) if (t.el !== el) t.el.classList.remove("idle");
    if (!el) return;
    el.classList.remove("idle");
    fullIdleTimer = setTimeout(() => {
      // Col puntatore sopra i pulsanti restano visibili.
      if (!el.querySelector(".tile-actions:hover")) el.classList.add("idle");
      else fullActivity();
    }, FULL_IDLE_MS);
  }
  for (const ev of ["pointermove", "pointerdown", "keydown"]) {
    document.addEventListener(ev, () => { if (fullIdleTimer || fullTile()) fullActivity(); }, { passive: true });
  }
  function exitFull() {
    fsWant = null;
    const fs = fsElement();
    const exit = document.exitFullscreen || document.webkitExitFullscreen;
    if (fs && exit) {
      try { const r = exit.call(document); if (r && r.catch) r.catch(() => {}); } catch (_) {}
    }
    if (maxed) { maxed.classList.remove("maximized"); maxed = null; syncFull(); changed(); }
  }
  function toggleFull(el) {
    if (fsElement() || maxed) { exitFull(); return; }
    const req = el.requestFullscreen || el.webkitRequestFullscreen;
    const enabled = document.fullscreenEnabled || document.webkitFullscreenEnabled;
    if (!req || enabled === false) { maximize(el); return; }
    fsWant = el;
    fsAt = performance.now();
    try {
      const r = req.call(el);
      if (r && r.catch) r.catch(() => { if (fsWant === el) { fsWant = null; maximize(el); } });
    } catch (_) { fsWant = null; maximize(el); }
  }
  function onFullscreenChange() {
    const fs = fsElement();
    if (!fs && fsWant && performance.now() - fsAt < 1500) {
      // Uscita subito dopo l'ingresso senza averla chiesta: la piattaforma non regge lo
      // schermo intero vero, si ripiega sul riquadro a tutta finestra.
      const el = fsWant;
      fsWant = null;
      if (el.isConnected) maximize(el);
    } else if (!fs) {
      fsWant = null;
    }
    syncFull();
    // Gli spostamenti rimandati durante lo schermo intero si applicano ora.
    changed();
  }
  document.addEventListener("fullscreenchange", onFullscreenChange);
  document.addEventListener("webkitfullscreenchange", onFullscreenChange);
  document.addEventListener("keydown", (e) => { if (e.key === "Escape" && maxed) exitFull(); });

  // ---------- proporzioni dei video ----------
  // Una camera in verticale (telefono) ha il riquadro in verticale, invece di un 16:9
  // che la ritaglia. `ar` = larghezza/altezza del video se verticale, 0 altrimenti.
  function mediaSize(m) {
    if (!m) return [0, 0];
    return m.tagName === "VIDEO" ? [m.videoWidth, m.videoHeight] : [m.naturalWidth, m.naturalHeight];
  }
  function checkAspect(t) {
    const [w, h] = mediaSize(t.track ? t.video : null);
    const ar = w && h && h > w * 1.05 ? Math.max(0.45, w / h) : 0;
    if (Math.abs(ar - (t.ar || 0)) < 0.01) return false;
    t.ar = ar;
    t.el.classList.toggle("portrait", ar > 0);
    if (ar) t.el.style.setProperty("--ar", ar.toFixed(4));
    else t.el.style.removeProperty("--ar");
    return true;
  }
  function checkAspects() {
    let changedAny = false;
    for (const t of tiles.values()) changedAny = checkAspect(t) || changedAny;
    if (changedAny) layoutGrid();
    // Con i flussi MJPEG nativi non c'è un evento per il cambio di misura: si controlla
    // ogni secondo finché ci sono riquadri.
    if (tiles.size && !aspectTimer) aspectTimer = setInterval(checkAspects, 1000);
    if (!tiles.size && aspectTimer) { clearInterval(aspectTimer); aspectTimer = null; }
  }

  function makeTile(key) {
    const el = document.createElement("div");
    el.className = "tile";
    el.dataset.key = key;
    el.innerHTML =
      '<div class="tile-avatar"><span class="tile-initials"></span></div>' +
      '<div class="tile-badges"><span class="tile-hand" title="Mano alzata">' + icon("hand") + "</span>" +
      '<span class="tile-hd" title="Alta qualità (1080p)">HD</span>' +
      '<span class="tile-sb" title="Soundboard">' + icon("volume") + '<span class="tile-sb-name"></span></span></div>' +
      '<div class="tile-actions">' +
      '<button type="button" class="tile-btn" data-act="pin" title="Metti in evidenza">' + icon("pin") + "</button>" +
      '<button type="button" class="tile-btn" data-act="full" title="Schermo intero">' + icon("expand") + "</button>" +
      "</div>" +
      '<div class="tile-label"><span class="tile-mic">' + icon("micOff") + '</span><span class="tile-name"></span></div>';
    el.addEventListener("click", (e) => {
      const act = e.target.closest("[data-act]");
      if (act && act.dataset.act === "full") {
        e.stopPropagation();
        toggleFull(el);
        return;
      }
      // A schermo intero un clic non cambia la disposizione della griglia.
      if (isFull(el)) return;
      // Clic su un riquadro → in evidenza da solo. Clic su quello già in evidenza:
      // - tra più schermi affiancati → resta solo lui;
      // - schermo fissato mentre altri condividono → di nuovo tutti gli schermi;
      // - altrimenti → griglia.
      if (!el.classList.contains("main")) pin = key;
      else if (mainBox.children.length > 1) pin = key;
      else if (pin && pin !== "grid" && el.classList.contains("screen") && knownScreens.size > 1) pin = null;
      else pin = "grid";
      changed();
    });
    el.addEventListener("dblclick", () => toggleFull(el));
    // Clic destro: menu dell'utente (volume, profilo, silenzia), aperto dall'app.
    el.addEventListener("contextmenu", (e) => {
      const user = el.dataset.user;
      if (!user || !window.__faxTileMenu) return;
      e.preventDefault();
      window.__faxTileMenu({ user, x: e.clientX, y: e.clientY });
    });
    const t = { el, video: null, track: null, sentW: 0, ar: 0 };
    tiles.set(key, t);
    if (tileObs) tileObs.observe(el);
    return t;
  }

  // `track` è una traccia livekit-client oppure, nelle chiamate native, l'URL
  // del flusso MJPEG.
  function setVideo(t, track, local, screen) {
    if (t.track === track) return;
    if (t.track && typeof t.track !== "string") t.track.detach(t.video);
    if (t.video) { t.video.removeAttribute("src"); t.video.remove(); t.video = null; }
    t.track = track;
    t.sentW = 0;
    if (typeof track === "string") {
      const img = document.createElement("img");
      img.className = "tile-img";
      img.alt = "";
      img.draggable = false;
      img.decoding = "async";
      if (local && !screen) img.classList.add("mirror");
      img.addEventListener("load", () => { if (checkAspect(t)) layoutGrid(); });
      t.el.prepend(img);
      t.video = img;
      // A griglia nascosta il flusso parte solo quando la vista torna visibile.
      if (!parked()) { reportSize(t); img.src = track; }
    } else if (track) {
      const v = document.createElement("video");
      v.autoplay = true;
      v.playsInline = true;
      v.muted = true; // l'audio passa dagli elementi <audio> separati
      if (local && !screen) v.classList.add("mirror");
      // `resize` arriva anche quando il telefono di chi trasmette ruota.
      const fit = () => { if (checkAspect(t)) layoutGrid(); };
      v.addEventListener("loadedmetadata", fit);
      v.addEventListener("resize", fit);
      t.el.prepend(v);
      track.attach(v);
      t.video = v;
    }
    checkAspect(t);
  }

  // Partecipanti in forma comune ai due motori.
  function people() {
    if (nat) {
      return (nat.participants || []).map((p) => ({
        id: p.id, user: p.user, local: !!p.local, mic: !!p.mic, speaking: !!p.speaking,
        hand: p.hand || 0, cam: p.cam_url || null, screen: p.screen_url || null,
        hdCam: !!p.hd_cam, hdScreen: !!p.hd_screen,
      }));
    }
    const lp = room.localParticipant;
    const S = LivekitClient.Track.Source;
    return participants().map((p) => ({
      id: p.identity, user: mxid(p), local: p === lp, mic: !!p.isMicrophoneEnabled,
      speaking: speakingOf(p), hand: handOf(p), cam: videoTrack(p, S.Camera),
      screen: p.isScreenShareEnabled ? videoTrack(p, S.ScreenShare) : null,
      hdCam: hdOf(p, "cam"), hdScreen: hdOf(p, "screen"),
    }));
  }

  function updateTile(key, p, screen) {
    const t = tiles.get(key) || makeTile(key);
    const local = p.local;
    const track = screen ? p.screen : p.cam;
    setVideo(t, track, local, screen);
    const name = shortName(p.user);
    t.el.dataset.user = p.user || "";
    const c = t.el.classList;
    c.toggle("screen", screen);
    c.toggle("local", local);
    c.toggle("has-video", !!track);
    c.toggle("speaking", !screen && p.speaking && p.mic);
    c.toggle("mic-off", !screen && !p.mic);
    c.toggle("hand", !screen && !!p.hand);
    c.toggle("hd", !!track && (screen ? p.hdScreen : p.hdCam));
    const sb = screen ? null : sbOf(p.user);
    c.toggle("sb", !!sb);
    t.el.querySelector(".tile-sb-name").textContent = sb ? sb.name : "";
    const av = t.el.querySelector(".tile-avatar");
    av.style.setProperty("--h", hue(p.user));
    t.el.querySelector(".tile-initials").textContent = initials(p.user);
    t.el.querySelector(".tile-name").textContent =
      screen ? "Schermo di " + name + (local ? " (tu)" : "") : name + (local ? " (tu)" : "");
    return t;
  }

  function render() {
    if (!stage) return;
    if (room) syncMeters();
    if (!room && !nat) {
      for (const t of tiles.values()) { setVideo(t, null); if (tileObs) tileObs.unobserve(t.el); t.el.remove(); }
      tiles.clear();
      return;
    }
    const order = [];
    const screens = [];
    for (const p of people()) {
      order.push(updateTile("cam:" + p.id, p, false));
      if (p.screen) {
        const key = "screen:" + p.id;
        // Una nuova condivisione torna in automatico in evidenza.
        if (!knownScreens.has(key)) { knownScreens.add(key); if (pin === "grid") pin = null; }
        screens.push(updateTile(key, p, true));
      }
    }
    for (const k of [...knownScreens]) if (!screens.some((t) => t.el.dataset.key === k)) knownScreens.delete(k);
    const all = [...screens, ...order];
    const live = new Set(all.map((t) => t.el.dataset.key));
    for (const [k, t] of tiles) {
      if (!live.has(k)) {
        if (maxed === t.el) { maxed = null; syncFull(); }
        setVideo(t, null); if (tileObs) tileObs.unobserve(t.el); t.el.remove(); tiles.delete(k);
      }
    }
    if (pin && pin !== "grid" && !tiles.has(pin)) pin = null;

    // In evidenza: il riquadro scelto, altrimenti tutte le condivisioni schermo
    // affiancate (fino a 4, come Google Meet), con le camere nella striscia.
    let focus = [];
    if (pin && pin !== "grid" && tiles.has(pin)) focus = [tiles.get(pin)];
    else if (!pin && screens.length) focus = screens.slice(0, MAX_SIDE_BY_SIDE);
    if (all.length < 2) focus = [];

    stage.classList.toggle("focus", focus.length > 0);
    mainBox.dataset.n = String(focus.length);
    for (const t of all) {
      const main = focus.includes(t);
      t.el.classList.toggle("main", main);
      t.el.classList.toggle("pinned", main && pin === t.el.dataset.key);
      const parent = focus.length ? (main ? mainBox : strip) : gridBox;
      // Spostare nel DOM l'elemento a schermo intero fa uscire dallo schermo intero:
      // resta dov'è finché non se ne esce (poi `fullscreenchange` ridisegna).
      if (t.el.parentElement !== parent && t.el !== fsElement()) parent.appendChild(t.el);
    }
    // Ordine stabile nella griglia, nella striscia e tra gli schermi affiancati, toccando
    // il DOM solo se l'ordine è davvero cambiato (vedi sopra).
    const fs = fsElement();
    for (const box of [gridBox, mainBox, strip]) {
      const want = all.map((t) => t.el).filter((el) => el.parentElement === box);
      const have = [...box.children];
      if (want.length === have.length && want.every((el, i) => el === have[i])) continue;
      if (fs && box.contains(fs)) continue;
      for (const el of want) box.appendChild(el);
    }
    checkAspects();
    layoutGrid();
    playAll();
  }

  // Sceglie l'altezza comune dei riquadri più grande possibile: ogni riquadro è largo
  // altezza × proporzioni (16:9, o quelle del video se è in verticale) e le righe vanno a
  // capo come nel flex-wrap della griglia.
  function layoutGrid() {
    if (!gridBox || stage.classList.contains("focus")) return;
    const items = [...gridBox.children];
    const W = gridBox.clientWidth - 1, H = gridBox.clientHeight;
    if (!items.length || W <= 0 || !H) return;
    const gap = 8;
    const ars = items.map((el) => { const t = tiles.get(el.dataset.key); return t && t.ar ? t.ar : 16 / 9; });
    const fits = (h) => {
      let rows = 1, x = 0;
      for (const a of ars) {
        const w = a * h;
        if (w > W) return false;
        if (x > 0 && x + gap + w > W) { rows++; x = w; } else x += (x > 0 ? gap : 0) + w;
      }
      return rows * h + (rows - 1) * gap <= H;
    };
    let lo = 0, hi = H;
    for (let i = 0; i < 20; i++) { const mid = (lo + hi) / 2; if (fits(mid)) lo = mid; else hi = mid; }
    gridBox.style.setProperty("--tile-h", Math.floor(lo) + "px");
  }

  function playAll() {
    if (!stage) return;
    for (const v of stage.querySelectorAll("video")) if (v.paused) v.play().catch(() => {});
  }

  function attachAudio(track, participant) {
    if (track.kind !== "audio") return;
    const a = track.attach();
    a.dataset.sid = track.sid;
    a.dataset.user = participant ? mxid(participant) : "";
    a.addEventListener("volumechange", keepSilent);
    audioHost.appendChild(a);
    setElementGain(a, callGain(a.dataset.user));
  }

  // ---------- amplificazione oltre il 100% ----------
  // `<audio>.volume` arriva al massimo a 1: oltre, l'audio passa da un GainNode e da un
  // secondo elemento (che segue l'uscita audio scelta), mentre l'originale resta muto.
  // L'originale va comunque tenuto in riproduzione: Chrome passa a Web Audio un flusso
  // WebRTC remoto solo se un elemento lo sta riproducendo.
  const MAX_USER_VOLUME = 200;
  let boostCtx = null;
  const boosts = new Map(); // <audio> di LiveKit → { src, gain, out }
  function setElementGain(a, g) {
    if (!(g > 1)) {
      dropBoost(a);
      setElementVolume(a, Math.max(0, g || 0));
      return;
    }
    const b = boosts.get(a) || makeBoost(a);
    setElementVolume(a, b ? 0 : 1);
    if (b) b.gain.gain.value = g;
  }
  // Un elemento da non sentire ha volume 0 *e* muto. Il solo muto non basta: a ogni
  // accensione del microfono (e condivisione dello schermo con audio) livekit-client chiama
  // `startAudio`, che mette `muted = false` su tutti gli elementi; oltre il 100% si
  // sentivano così insieme l'originale e la copia amplificata, come un'eco. Il solo volume
  // non basta su iOS, dove è in sola lettura: lì il muto lo rimette `keepSilent`.
  const silent = new WeakSet();
  function setElementVolume(a, v) {
    if (v > 0) silent.delete(a); else silent.add(a);
    a.volume = v;
    a.muted = !(v > 0);
  }
  function keepSilent(e) {
    if (silent.has(e.target) && !e.target.muted) e.target.muted = true;
  }
  function makeBoost(a) {
    const stream = a.srcObject;
    if (!stream || !stream.getAudioTracks || !stream.getAudioTracks().length) return null;
    try {
      if (!boostCtx) boostCtx = new (window.AudioContext || window.webkitAudioContext)();
      if (boostCtx.state === "suspended") boostCtx.resume().catch(() => {});
      const src = boostCtx.createMediaStreamSource(stream);
      const gain = boostCtx.createGain();
      const dst = boostCtx.createMediaStreamDestination();
      src.connect(gain);
      gain.connect(dst);
      const out = document.createElement("audio");
      out.autoplay = true;
      out.dataset.boost = "1";
      out.srcObject = dst.stream;
      const sink = prefs().audioOutput;
      if (sink && out.setSinkId) out.setSinkId(sink).catch(() => {});
      audioHost.appendChild(out);
      out.play().catch(() => {});
      const b = { src, gain, out };
      boosts.set(a, b);
      return b;
    } catch (e) {
      console.warn("faxCall: amplificazione", e);
      return null;
    }
  }
  function dropBoost(a) {
    const b = boosts.get(a);
    if (!b) return;
    boosts.delete(a);
    try { b.src.disconnect(); b.gain.disconnect(); } catch (_) {}
    b.out.srcObject = null;
    b.out.remove();
  }
  function dropAllBoosts() {
    for (const a of [...boosts.keys()]) dropBoost(a);
  }
  function sinkBoosts(id) {
    for (const b of boosts.values()) if (b.out.setSinkId) b.out.setSinkId(id || "").catch(() => {});
  }

  // ---------- volume per persona (solo per sé, come su Discord) ----------
  const USER_AUDIO_KEY = "fax-call-user-audio";
  // MXID → { volume: 0-200, muted }. Si salvano solo le persone diverse dal predefinito.
  function userAudio() {
    try { return JSON.parse(localStorage.getItem(USER_AUDIO_KEY) || "{}") || {}; } catch (_) { return {}; }
  }
  function userGain(user) {
    const u = userAudio()[user];
    if (!u) return 1;
    if (u.muted) return 0;
    return Math.max(0, Math.min(MAX_USER_VOLUME, u.volume == null ? 100 : u.volume)) / 100;
  }
  // Volume di una persona in questa chiamata: generale × suo, o niente con l'audio spento.
  function callGain(user) {
    return isDeaf() ? 0 : (prefs().volume / 100) * userGain(user || "");
  }
  function applyVolumes() {
    if (!audioHost) return;
    for (const a of audioHost.querySelectorAll("audio:not([data-boost])")) setElementGain(a, callGain(a.dataset.user));
  }
  function setUserAudio(user, patch) {
    const all = userAudio();
    const cur = Object.assign({ volume: 100, muted: false }, all[user] || {}, patch || {});
    cur.volume = Math.max(0, Math.min(MAX_USER_VOLUME, Math.round(Number(cur.volume) || 0)));
    if (cur.volume === 100 && !cur.muted) delete all[user]; else all[user] = cur;
    try { localStorage.setItem(USER_AUDIO_KEY, JSON.stringify(all)); } catch (_) {}
    applyVolumes();
    return cur;
  }

  // ---------- soundboard ----------
  // Un suono è un messaggio dati a tutti ({ t: "sb", id } per quelli inclusi nell'app,
  // { t: "sb", url, name } per quelli della stanza): ognuno lo riproduce da sé, col
  // proprio volume, a meno di aver silenziato la soundboard.
  // Cliccare di nuovo un suono che si sta suonando lo ferma per tutti ({ t: "sb-stop" }).
  // Mentre un suono suona, il riquadro di chi l'ha mandato è evidenziato.
  const SB_TOPIC = "soundboard";
  const SB_MAX_MS = 10000;
  const SAY_MAX_MS = 30000;    // testo letto con /say ({ say: true })
  let sbPlaying = [];          // { a, from, key, name, own, timer }
  function sbKey(msg) { return String(msg.key || msg.id || msg.url || ""); }
  function sbOf(user) { return sbPlaying.find((x) => x.from && x.from === user) || null; }
  function sbDone(entry) {
    if (!sbPlaying.includes(entry)) return;
    clearTimeout(entry.timer);
    try { entry.a.pause(); } catch (_) {}
    sbPlaying = sbPlaying.filter((x) => x !== entry);
    changed();
  }
  function stopSoundsOf(from, key) {
    for (const x of sbPlaying.slice()) if (x.from === (from || "") && (!key || x.key === key)) sbDone(x);
  }
  function soundUrl(msg) {
    if (msg.url) return msg.url;
    const base = window.FAX_SOUNDBOARD_BASE || "";
    return msg.id && /^[\w-]+$/.test(msg.id) ? base + "/" + msg.id + "/" + msg.id + ".mp3" : null;
  }
  // Suona (o ferma) un suono arrivato da un altro partecipante, o il proprio (`own`:
  // si sente anche con la soundboard silenziata, che riguarda solo i suoni degli altri).
  async function playSound(msg, own) {
    if (!msg) return false;
    if (msg.t === "sb-stop") { stopSoundsOf(msg.from, sbKey(msg)); return true; }
    if (msg.t !== "sb") return false;
    const pr = prefs();
    if ((pr.soundboardMuted || isDeaf()) && !own) return false;
    const url = soundUrl(msg);
    // I suoni della stanza sono URL dello storage: solo http(s), niente altri schemi.
    if (!url || (msg.url && !/^https?:\/\//.test(msg.url))) return false;
    // Un nuovo suono della stessa persona prende il posto del precedente.
    stopSoundsOf(msg.from);
    const a = new Audio(url);
    a.volume = (pr.volume / 100) * (pr.soundboardVolume == null ? 0.8 : pr.soundboardVolume / 100);
    const entry = { a, from: String(msg.from || ""), key: sbKey(msg), name: String(msg.name || "").slice(0, 60), own: !!own, timer: 0 };
    // Al massimo 10 secondi, come i suoni caricati dagli utenti (30 per /say).
    entry.timer = setTimeout(() => sbDone(entry), msg.say ? SAY_MAX_MS : SB_MAX_MS);
    a.addEventListener("ended", () => sbDone(entry));
    a.addEventListener("error", () => sbDone(entry));
    sbPlaying.push(entry);
    changed();
    if (pr.audioOutput && a.setSinkId) { try { await a.setSinkId(pr.audioOutput); } catch (_) {} }
    if (!sbPlaying.includes(entry)) return false; // fermato nel frattempo
    try { await a.play(); } catch (e) { console.warn("faxCall: suono", e); sbDone(entry); return false; }
    return true;
  }
  function stopSounds() {
    for (const x of sbPlaying.slice()) sbDone(x);
  }
  function stopOthersSounds() {
    for (const x of sbPlaying.slice()) if (!x.own) sbDone(x);
  }
  // Prima la parte locale: il proprio suono parte (o si ferma) subito, senza aspettare la
  // rete. Restituisce il messaggio da mandare agli altri: il suono, o il suo stop se era
  // già in corso (secondo clic sullo stesso suono).
  function localSound(msg) {
    const key = sbKey(msg);
    const from = String(msg.from || "");
    const mine = sbPlaying.some((x) => x.from === from && x.key === key);
    const out = mine ? { t: "sb-stop", from, key } : msg;
    playSound(out, true);
    return out;
  }
  // Manda il suono a tutti e lo suona anche qui (i messaggi dati non tornano al mittente).
  async function sendSound(msg) {
    const r = room;
    if (!r) throw new Error("non sei in chiamata");
    const out = localSound(msg);
    const data = new TextEncoder().encode(JSON.stringify(out));
    await r.localParticipant.publishData(data, { reliable: true, topic: SB_TOPIC });
    return out.t === "sb" ? "playing" : "stopped";
  }
  // Si risolve quando il suono `key` di `from` smette di suonare qui.
  function soundEnded(from, key) {
    return new Promise((res) => {
      const tick = () => (sbPlaying.some((x) => x.from === from && x.key === key) ? setTimeout(tick, 200) : res(true));
      tick();
    });
  }

  // ---------- API ----------
  async function join(url, token, opts) {
    opts = opts || {};
    // Sul desktop Linux non si passa da qui (motore nativo, `src/rtc`); altrove un
    // messaggio chiaro è meglio di quello generico di LiveKit.
    if (typeof RTCPeerConnection === "undefined") throw new Error("WebRTC non disponibile in questo browser.");
    ensureDom();
    const LK = await loadLiveKit();
    if (room) await leave();
    status = "connecting";
    pin = null;
    knownScreens = new Set();
    hd = { cam: false, screen: false };
    deaf = false;
    const pr = prefs();
    const VP = LK.VideoPresets || {};
    const r = new LK.Room({
      // La misura dei riquadri conta in pixel del dispositivo: su schermi HiDPI si
      // riceve lo strato giusto invece di uno sgranato.
      adaptiveStream: { pixelDensity: "screen" },
      dynacast: true,
      publishDefaults: {
        simulcast: true,
        // Camera: vedi `camOptions()` (720p30 a 2,5 Mbps, o 1080p in alta qualità).
        videoEncoding: camOptions().publish.videoEncoding,
        videoSimulcastLayers: camOptions().publish.videoSimulcastLayers,
        // Simulcast anche sulla condivisione schermo: chi ha una linea lenta riceve uno
        // strato leggero (720p a 5 fps) invece di bloccarsi sul 1080p.
        screenShareSimulcastLayers:
          LK.ScreenSharePresets && LK.ScreenSharePresets.h720fps15 ? [LK.ScreenSharePresets.h720fps15] : undefined,
      },
      audioCaptureDefaults: audioConstraints(pr),
      videoCaptureDefaults: Object.assign(
        { resolution: VP.h720 ? VP.h720.resolution : { width: 1280, height: 720, frameRate: 30 } },
        pr.videoInput ? { deviceId: pr.videoInput } : {},
      ),
      audioOutput: pr.audioOutput ? { deviceId: pr.audioOutput } : undefined,
    });
    room = r;
    const E = LK.RoomEvent;
    const guard = (fn) => (...a) => { if (room === r) fn(...a); };
    r.on(E.TrackSubscribed, guard((t, _pub, p) => { attachAudio(t, p); changed(); }))
      .on(E.DataReceived, guard((payload, p, _kind, topic) => {
        if (topic !== SB_TOPIC || !p) return;
        // Il mittente è quello dell'evento, non quello scritto nel messaggio.
        try { playSound({ ...JSON.parse(new TextDecoder().decode(payload)), from: mxid(p) }); } catch (_) {}
      }))
      .on(E.TrackUnsubscribed, guard((t) => { t.detach().forEach((e) => { dropBoost(e); e.remove(); }); changed(); }))
      .on(E.ParticipantConnected, guard(changed))
      .on(E.ParticipantDisconnected, guard(changed))
      .on(E.TrackMuted, guard(changed))
      .on(E.TrackUnmuted, guard(changed))
      .on(E.LocalTrackPublished, guard(changed))
      .on(E.LocalTrackUnpublished, guard(changed))
      .on(E.TrackPublished, guard(changed))
      .on(E.TrackUnpublished, guard(changed))
      .on(E.ActiveSpeakersChanged, guard(changed))
      .on(E.ConnectionQualityChanged, guard(changed))
      .on(E.ParticipantAttributesChanged, guard(changed))
      .on(E.Reconnecting, guard(() => { status = "reconnecting"; changed(); }))
      .on(E.Reconnected, guard(() => { status = "connected"; changed(); }))
      .on(E.MediaDevicesError, guard((e) => console.warn("faxCall: dispositivi", e)))
      .on(E.Disconnected, guard(() => { cleanup(); }));
    // Se la rete blocca le porte di LiveKit la connessione può restare appesa a
    // lungo: dopo 25 s si rinuncia con un messaggio chiaro.
    let timer;
    try {
      await Promise.race([
        r.connect(url, token),
        new Promise((_, rej) => {
          timer = setTimeout(() => rej(new Error(
            "il server delle chiamate non risponde. La rete potrebbe bloccare le porte delle " +
            "chiamate (es. rete aziendale): prova con un'altra connessione.")), 25000);
        }),
      ]);
    } catch (e) {
      if (room === r) { room = null; status = "idle"; }
      r.disconnect().catch(() => {});
      throw e;
    } finally {
      clearTimeout(timer);
    }
    // Uscito (o entrato altrove) mentre si connetteva: la stanza è orfana.
    if (room !== r) {
      r.disconnect().catch(() => {});
      throw new Error("connessione annullata");
    }
    status = "connected";
    // Il ping cambia senza eventi: lo si rimanda all'app quando varia.
    clearInterval(pingTimer);
    lastRtt = 0;
    pingTimer = setInterval(() => {
      if (room !== r) return;
      const v = rtt();
      if (Math.abs(v - lastRtt) >= 5) { lastRtt = v; emit(); }
    }, 2000);
    let warning = null;
    try {
      if (opts.mic !== false) {
        await r.localParticipant.setMicrophoneEnabled(true);
        warning = await applyNoiseSafe();
      }
    } catch (e) { warning = "Microfono non disponibile: " + (e.message || e); }
    try {
      if (opts.cam) {
        const o = camOptions();
        await r.localParticipant.setCameraEnabled(true, o.capture, o.publish);
        warning = (await applyEffectSafe()) || warning;
      }
    } catch (e) { warning = "Camera non disponibile: " + (e.message || e); }
    changed();
    return { warning };
  }

  function cleanup() {
    room = null;
    status = "idle";
    clearInterval(pingTimer);
    pingTimer = null;
    stopMeters();
    pin = null;
    hd = { cam: false, screen: false };
    deaf = false;
    render();
    dropAllBoosts();
    if (audioHost) audioHost.innerHTML = "";
    stopSounds();
    exitFull();
    emit();
  }

  async function leave() {
    const r = room;
    if (r) {
      room = null;
      try { await r.disconnect(); } catch (_) {}
    }
    cleanup();
    return true;
  }

  function lp() {
    if (!room) throw new Error("non sei in chiamata");
    return room.localParticipant;
  }

  async function toggleMic() {
    const p = lp();
    await p.setMicrophoneEnabled(!p.isMicrophoneEnabled);
    if (p.isMicrophoneEnabled) {
      const w = await applyNoiseSafe();
      if (w) console.warn("faxCall:", w);
    }
    changed();
    return p.isMicrophoneEnabled;
  }

  // Spegne o riaccende l'audio di tutta la chiamata, soundboard degli altri compresa. Il
  // proprio microfono non cambia.
  function toggleAudio() {
    lp();
    deaf = !deaf;
    applyVolumes();
    if (deaf) stopOthersSounds();
    changed();
    return deaf;
  }

  async function toggleCam() {
    const p = lp();
    if (p.isCameraEnabled) {
      await p.setCameraEnabled(false);
    } else {
      const o = camOptions();
      await p.setCameraEnabled(true, o.capture, o.publish);
    }
    if (p.isCameraEnabled) await applyEffectSafe();
    changed();
    return p.isCameraEnabled;
  }

  // Applica (o toglie) l'effetto della webcam scelto nelle impostazioni alla camera
  // pubblicata. Si chiama a ogni accensione della camera e quando cambia la preferenza.
  async function applyEffect() {
    if (!room || !window.faxEffects || !window.faxEffects.supported()) return;
    const pub = room.localParticipant.getTrackPublication(LivekitClient.Track.Source.Camera);
    const t = pub && pub.track;
    if (!t || !t.setProcessor) return;
    const pr = prefs();
    const want = pr.bgEffect === "blur" || (pr.bgEffect === "image" && pr.bgImage) ? pr.bgEffect : "none";
    const current = t.getProcessor ? t.getProcessor() : t.processor;
    if (current) await t.stopProcessor();
    if (want !== "none") await t.setProcessor(window.faxEffects.processor(want, pr.bgImage));
  }

  // Filtro del rumore scelto (`noiseFilter`), o null se spento o non supportato qui.
  function noiseKind(pr) {
    const k = pr.noiseFilter;
    if (!k || k === "off" || !window.faxNoise || !window.faxNoise.supported()) return null;
    return window.faxNoise.kinds.includes(k) ? k : null;
  }

  // Applica (o toglie) la rimozione del rumore al microfono pubblicato. Si chiama a ogni
  // accensione del microfono e quando cambia la preferenza.
  async function applyNoise() {
    if (!room) return;
    const pub = room.localParticipant.getTrackPublication(LivekitClient.Track.Source.Microphone);
    const t = pub && pub.track;
    if (!t || !t.setProcessor) return;
    const want = noiseKind(prefs());
    const current = t.getProcessor ? t.getProcessor() : t.processor;
    if (want && current && current.name === "fax-noise-" + want) return;
    if (!want && !current) return;
    if (current) await t.stopProcessor();
    if (!want) return;
    // LiveKit vuole un AudioContext sulla traccia per i processori audio.
    if (!t.audioContext) await t.setAudioContext(window.faxNoise.context());
    await t.setProcessor(window.faxNoise.processor(want));
  }

  // Un filtro che non parte non deve togliere il microfono: si resta senza filtro.
  async function applyNoiseSafe() {
    try { await applyNoise(); } catch (e) {
      console.warn("faxCall: rimozione del rumore", e);
      return "Rimozione del rumore non disponibile: " + (e.message || e);
    }
    return null;
  }

  // Un effetto che non parte non deve impedire di usare la camera.
  async function applyEffectSafe() {
    try { await applyEffect(); } catch (e) {
      console.warn("faxCall: effetto webcam", e);
      return "Effetto della webcam non disponibile: " + (e.message || e);
    }
    return null;
  }

  // Opzioni di cattura e di pubblicazione della camera.
  // Normale: 720p30 a 2,5 Mbps (i predefiniti di LiveKit sono 1,7 Mbps) e strati
  // simulcast 180p/540p invece di 180p/360p, così i riquadri medi non scendono a 360p.
  // Alta qualità: 1080p30 a 5 Mbps con strati 360p/720p. Il simulcast resta: chi ha poca
  // banda o un riquadro piccolo riceve uno strato basso, e con `dynacast` il 1080p si
  // codifica solo se qualcuno lo guarda davvero.
  function camOptions() {
    const LK = window.LivekitClient;
    const VP = (LK && LK.VideoPresets) || {};
    const pr = prefs();
    const capture = Object.assign(
      { resolution: hd.cam ? { width: 1920, height: 1080, frameRate: 30 } : { width: 1280, height: 720, frameRate: 30 } },
      pr.videoInput ? { deviceId: pr.videoInput } : {},
    );
    const publish = hd.cam
      ? {
          videoEncoding: { maxBitrate: 5000000, maxFramerate: 30 },
          videoSimulcastLayers: VP.h360 && VP.h720 ? [VP.h360, VP.h720] : undefined,
        }
      : {
          videoEncoding: { maxBitrate: 2500000, maxFramerate: 30 },
          videoSimulcastLayers: VP.h180 && VP.h540 ? [VP.h180, VP.h540] : undefined,
        };
    return { capture, publish };
  }

  // Opzioni di cattura e di pubblicazione della condivisione schermo.
  // Le impostazioni predefinite di LiveKit (1080p a 15 fps, risoluzione prima di tutto, e
  // uno strato simulcast a 5 fps) danno pochi fotogrammi anche con una buona connessione.
  // In modalità «fluida» si chiedono 30 fps e, se la banda o la CPU non bastano, si
  // sacrifica la risoluzione invece dei fotogrammi; «testo nitido» fa il contrario.
  // In alta qualità i fotogrammi raddoppiano (60 fps fluida, 30 testo nitido) e la banda
  // sale a 8 / 6 Mbps, con strati 360p15 e 720p per chi guarda in piccolo o ha poca banda.
  // Si resta su VP8 con simulcast: con VP9 livekit-client pubblica la condivisione
  // schermo in un solo strato (L1T3), e chi ha una linea lenta resterebbe senza.
  function screenOptions() {
    const LK = window.LivekitClient;
    const SP = (LK && LK.ScreenSharePresets) || {};
    const motion = prefs().screenMode !== "detail";
    if (hd.screen) {
      const fps = motion ? 60 : 30;
      const top = motion ? SP.h720fps30 : SP.h720fps15;
      return {
        capture: {
          audio: true,
          selfBrowserSurface: "exclude",
          resolution: { width: 1920, height: 1080, frameRate: fps },
          contentHint: motion ? "motion" : "detail",
        },
        publish: {
          screenShareEncoding: { maxBitrate: motion ? 8000000 : 6000000, maxFramerate: fps },
          degradationPreference: motion ? "maintain-framerate" : "maintain-resolution",
          screenShareSimulcastLayers: SP.h360fps15 && top ? [SP.h360fps15, top] : undefined,
        },
      };
    }
    const fps = motion ? 30 : 15;
    const capture = {
      audio: true,
      selfBrowserSurface: "exclude",
      resolution: { width: 1920, height: 1080, frameRate: fps },
      contentHint: motion ? "motion" : "detail",
    };
    const publish = {
      screenShareEncoding: { maxBitrate: motion ? 4000000 : 2500000, maxFramerate: fps },
      degradationPreference: motion ? "maintain-framerate" : "maintain-resolution",
    };
    if (LK && LK.ScreenSharePresets && LK.ScreenSharePresets.h720fps15) {
      publish.screenShareSimulcastLayers = [LK.ScreenSharePresets.h720fps15];
    }
    return { capture, publish };
  }

  async function toggleScreen() {
    const p = lp();
    try {
      if (p.isScreenShareEnabled) {
        await p.setScreenShareEnabled(false);
      } else {
        const o = screenOptions();
        await p.setScreenShareEnabled(true, o.capture, o.publish);
      }
    } catch (e) {
      // L'utente ha chiuso il selettore della condivisione: non è un errore.
      if (e && (e.name === "NotAllowedError" || e.name === "AbortError")) return p.isScreenShareEnabled;
      throw e;
    }
    changed();
    return p.isScreenShareEnabled;
  }

  // Pubblica agli altri quali video sono in alta qualità (badge «HD» sui riquadri).
  async function publishHd(p) {
    const v = [hd.cam && "cam", hd.screen && "screen"].filter(Boolean).join(",");
    try { await p.setAttributes({ hd: v }); } catch (e) { console.warn("faxCall: attributo hd", e); }
  }

  // Attiva o spegne l'alta qualità di camera e schermo. La codifica di una traccia
  // pubblicata non si cambia al volo: la si ripubblica (gli altri la perdono per circa
  // un secondo). Lo schermo riusa la stessa cattura, quindi il selettore non ricompare.
  async function setQuality(q) {
    const before = hd;
    hd = { cam: !!(q && q.cam), screen: !!(q && q.screen) };
    if (!room) return hd;
    const p = room.localParticipant;
    const S = LivekitClient.Track.Source;
    await publishHd(p);
    let warning = null;
    if (hd.cam !== before.cam) {
      const pub = p.getTrackPublication(S.Camera);
      // Anche con la camera spenta (traccia in muto) la si toglie: alla riaccensione
      // userebbe ancora la vecchia risoluzione.
      if (pub && pub.track) {
        const on = p.isCameraEnabled;
        await p.unpublishTrack(pub.track, true);
        if (on) {
          try {
            const o = camOptions();
            await p.setCameraEnabled(true, o.capture, o.publish);
            warning = await applyEffectSafe();
          } catch (e) { warning = "Camera non disponibile: " + (e.message || e); }
        }
      }
    }
    if (hd.screen !== before.screen) {
      const pub = p.getTrackPublication(S.ScreenShare);
      const t = pub && pub.track;
      if (t) {
        const o = screenOptions();
        const res = o.capture.resolution;
        await p.unpublishTrack(t, false);
        try {
          await t.mediaStreamTrack.applyConstraints({
            width: { ideal: res.width }, height: { ideal: res.height }, frameRate: { ideal: res.frameRate },
          });
        } catch (e) { console.warn("faxCall: vincoli dello schermo", e); }
        try {
          await p.publishTrack(t, Object.assign({ source: S.ScreenShare }, o.publish));
        } catch (e) {
          // Senza video si toglie anche l'audio della condivisione.
          try { await p.setScreenShareEnabled(false); } catch (_) {}
          t.stop();
          warning = "Condivisione schermo interrotta: " + (e.message || e);
        }
      }
    }
    changed();
    return { cam: hd.cam, screen: hd.screen, warning };
  }

  async function toggleHand() {
    const p = lp();
    const up = !handOf(p);
    await p.setAttributes({ hand: up ? String(Date.now()) : "" });
    changed();
    return up;
  }

  // Abbassa la mano (es. quando si inizia a parlare); no-op se è già giù.
  async function lowerHand() {
    if (room && handOf(room.localParticipant)) await toggleHand();
    return false;
  }

  function mount(slotId) {
    ensureDom();
    const slot = document.getElementById(slotId);
    if (!slot) return false;
    if (stage.parentElement !== slot) slot.appendChild(stage);
    setTimeout(() => { layoutGrid(); playAll(); resumeStreams(); }, 0);
    return true;
  }

  function unmount(slotId) {
    if (!stage) return true;
    const parent = stage.parentElement;
    if (parent && (!slotId || parent.id === slotId)) { parking.appendChild(stage); pauseStreams(); }
    return true;
  }

  function showGrid() { pin = "grid"; changed(); }

  // Chiamate native: Rust manda lo stato a ogni cambiamento (con gli URL dei video).
  function nativeState(st) {
    ensureDom();
    if (!st || st.status === "idle") {
      if (nat) { nat = null; status = "idle"; pin = null; stopSounds(); exitFull(); render(); }
      return true;
    }
    if (!nat) { pin = null; knownScreens = new Set(); }
    const wasDeaf = !!(nat && nat.deaf);
    nat = st;
    if (nat.deaf && !wasDeaf) stopOthersSounds();
    status = st.status;
    changed();
    return true;
  }

  // Un solo ascoltatore alla volta: l'app lo reimposta a ogni ingresso.
  function subscribe(cb) {
    listener = cb;
    emit();
  }

  // ---------- preferenze (impostazioni chiamate) ----------
  const PREFS_KEY = "fax-call-prefs";
  const DEFAULT_PREFS = {
    audioInput: "", videoInput: "", audioOutput: "",
    echoCancellation: true, noiseSuppression: true, autoGainControl: true,
    // Rimozione del rumore di fondo con una rete neurale (assets/noise.js), opzionale:
    // "off", "rnnoise" o "gtcrn". Predefinita la leggera.
    noiseFilter: "rnnoise",
    volume: 100, joinMic: true, joinCam: false,
    // Condivisione schermo: "motion" (fluida, 30 fps) o "detail" (testo nitido, 15 fps).
    screenMode: "motion",
    // Effetti della webcam (assets/effects.js): "none", "blur" o "image".
    bgEffect: "none", bgImage: "",
    // Soundboard: silenziata (non si sentono i suoni degli altri) e volume (0-100).
    soundboardMuted: false, soundboardVolume: 80,
  };

  // Versione delle preferenze salvate. 2: «noiseFilter» predefinito passa da "off" a
  // "rnnoise"; setPrefs salva tutto, quindi un "off" vecchio era quasi sempre il default.
  const PREFS_VERSION = 2;

  function prefs() {
    let saved = {};
    try { saved = JSON.parse(localStorage.getItem(PREFS_KEY) || "{}") || {}; } catch (_) {}
    if ((saved.version || 1) < 2 && saved.noiseFilter === "off") delete saved.noiseFilter;
    return Object.assign({}, DEFAULT_PREFS, saved, { version: PREFS_VERSION });
  }

  function audioConstraints(pr) {
    const c = {
      echoCancellation: pr.echoCancellation,
      noiseSuppression: pr.noiseSuppression,
      autoGainControl: pr.autoGainControl,
    };
    if (pr.audioInput) c.deviceId = pr.audioInput;
    return c;
  }

  // Salva le preferenze cambiate e, se si è in chiamata, le applica subito.
  async function setPrefs(patch) {
    const before = prefs();
    const next = Object.assign({}, before, patch || {});
    try { localStorage.setItem(PREFS_KEY, JSON.stringify(next)); } catch (_) {}
    const r = room;
    // L'effetto della webcam che non parte: la preferenza resta salvata, ma la UI
    // deve saperlo (altrimenti l'opzione risulta scelta senza effetto visibile).
    let fxError = null, noiseError = null;
    if (r) {
      try {
        if (next.audioInput !== before.audioInput) await r.switchActiveDevice("audioinput", next.audioInput || "default");
        if (next.videoInput !== before.videoInput && next.videoInput) await r.switchActiveDevice("videoinput", next.videoInput);
        if (next.audioOutput !== before.audioOutput) {
          await r.switchActiveDevice("audiooutput", next.audioOutput || "default");
          sinkBoosts(next.audioOutput);
        }
      } catch (e) { console.warn("faxCall: cambio dispositivo", e); }
      if (next.bgEffect !== before.bgEffect || next.bgImage !== before.bgImage) {
        try { await applyEffect(); } catch (e) {
          console.warn("faxCall: effetto", e);
          fxError = (e && e.message) || String(e);
        }
      }
      const proc = ["echoCancellation", "noiseSuppression", "autoGainControl"];
      if (proc.some((k) => next[k] !== before[k])) {
        const pub = r.localParticipant.getTrackPublication(LivekitClient.Track.Source.Microphone);
        if (pub && pub.track) {
          try { await pub.track.restartTrack(audioConstraints(next)); } catch (e) { console.warn("faxCall: audio", e); }
        }
      }
      if (next.noiseFilter !== before.noiseFilter) {
        try { await applyNoise(); } catch (e) {
          console.warn("faxCall: rimozione del rumore", e);
          noiseError = (e && e.message) || String(e);
        }
      }
    }
    if (next.volume !== before.volume) applyVolumes();
    if (next.soundboardMuted) stopSounds();
    if (fxError) throw new Error("effetto della webcam non disponibile (" + fxError + ")");
    if (noiseError) throw new Error("rimozione del rumore non disponibile (" + noiseError + ")");
    return next;
  }

  // Dispositivi disponibili. Senza permessi i nomi sono vuoti: `ask` li chiede.
  async function devices(ask) {
    const md = navigator.mediaDevices;
    if (!md || !md.enumerateDevices) return { supported: false, labels: false, sinks: false, hasCamera: false, audioinput: [], videoinput: [], audiooutput: [] };
    if (ask) {
      for (const c of [{ audio: true }, { video: true }]) {
        try { (await md.getUserMedia(c)).getTracks().forEach((t) => t.stop()); } catch (_) {}
      }
    }
    const list = await md.enumerateDevices();
    const out = {
      supported: true,
      labels: list.some((d) => d.label),
      sinks: typeof HTMLMediaElement !== "undefined" && "setSinkId" in HTMLMediaElement.prototype,
      audioinput: [], videoinput: [], audiooutput: [],
      // Prima del permesso le voci non hanno id né nome, ma ci sono: basta contarle.
      hasCamera: list.some((d) => d.kind === "videoinput"),
    };
    // WebKitGTK può elencare lo stesso dispositivo più volte: un id compare una volta sola.
    const seen = new Set();
    for (const d of list) {
      if (!out[d.kind] || !d.deviceId || d.deviceId === "default" || d.deviceId === "communications") continue;
      if (seen.has(d.kind + "|" + d.deviceId)) continue;
      seen.add(d.kind + "|" + d.deviceId);
      out[d.kind].push({ id: d.deviceId, label: d.label || "" });
    }
    return out;
  }

  // Prova del microfono: invia il livello (0..1) a `cb` finché non si chiama `stopMicTest`.
  let micTest = null;
  async function startMicTest(cb) {
    stopMicTest();
    const pr = prefs();
    const stream = await navigator.mediaDevices.getUserMedia({ audio: audioConstraints(pr) });
    const ctx = new (window.AudioContext || window.webkitAudioContext)({ sampleRate: 48000 });
    const an = ctx.createAnalyser();
    an.fftSize = 512;
    // Con la rimozione del rumore attiva il livello mostrato è quello già filtrato.
    let filtered = null;
    const kind = noiseKind(pr);
    if (kind) {
      try { filtered = await window.faxNoise.filter(ctx, stream.getAudioTracks()[0], kind); } catch (e) {
        console.warn("faxCall: rimozione del rumore", e);
      }
    }
    ctx.createMediaStreamSource(filtered ? new MediaStream([filtered.track]) : stream).connect(an);
    const buf = new Float32Array(an.fftSize);
    const test = { stream, ctx, filtered, timer: null };
    test.timer = setInterval(() => {
      an.getFloatTimeDomainData(buf);
      let sum = 0;
      for (const v of buf) sum += v * v;
      // RMS in scala percettiva: ~0.3 di RMS è già una voce forte.
      cb(Math.min(1, Math.sqrt(sum / buf.length) * 4));
    }, 60);
    micTest = test;
    return true;
  }

  function stopMicTest() {
    if (!micTest) return false;
    clearInterval(micTest.timer);
    if (micTest.filtered) micTest.filtered.stop();
    micTest.stream.getTracks().forEach((t) => t.stop());
    micTest.ctx.close().catch(() => {});
    micTest = null;
    return false;
  }

  // Prova delle casse: un breve doppio tono sull'uscita scelta.
  async function testSpeaker() {
    const pr = prefs();
    const ctx = new (window.AudioContext || window.webkitAudioContext)();
    const dest = ctx.createMediaStreamDestination();
    const gain = ctx.createGain();
    gain.connect(dest);
    const t0 = ctx.currentTime + 0.05;
    [[660, 0], [880, 0.25]].forEach(([f, dt]) => {
      const o = ctx.createOscillator();
      o.frequency.value = f;
      o.connect(gain);
      o.start(t0 + dt);
      o.stop(t0 + dt + 0.2);
    });
    gain.gain.setValueAtTime(0.0001, t0);
    gain.gain.exponentialRampToValueAtTime(0.25, t0 + 0.02);
    gain.gain.setValueAtTime(0.25, t0 + 0.42);
    gain.gain.exponentialRampToValueAtTime(0.0001, t0 + 0.45);
    const a = new Audio();
    a.srcObject = dest.stream;
    a.volume = pr.volume / 100;
    if (pr.audioOutput && a.setSinkId) {
      try { await a.setSinkId(pr.audioOutput); } catch (_) {}
    }
    await a.play();
    setTimeout(() => { a.pause(); ctx.close().catch(() => {}); }, 800);
    return true;
  }

  window.faxCall = {
    join, leave, toggleMic, toggleAudio, toggleCam, toggleScreen, toggleHand, lowerHand, setQuality,
    mount, unmount, showGrid, subscribe, nativeState, state: () => (room ? snapshot() : { status }),
    prefs, setPrefs, devices, startMicTest, stopMicTest, testSpeaker,
    userAudio, setUserAudio, playSound, sendSound, localSound, soundEnded,
  };
})();
