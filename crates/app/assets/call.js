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
  const LK_SRC = window.FAX_LIVEKIT_SRC ||
    "https://cdn.jsdelivr.net/npm/livekit-client@2/dist/livekit-client.umd.min.js";

  let lkLoading = null;
  function loadLiveKit() {
    if (window.LivekitClient) return Promise.resolve(window.LivekitClient);
    if (!lkLoading) {
      lkLoading = new Promise((resolve, reject) => {
        const s = document.createElement("script");
        s.src = LK_SRC;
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
    pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
    grid: '<rect width="7" height="7" x="3" y="3" rx="1"/><rect width="7" height="7" x="14" y="3" rx="1"/><rect width="7" height="7" x="14" y="14" rx="1"/><rect width="7" height="7" x="3" y="14" rx="1"/>',
    screen: '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>',
  };
  function icon(name) {
    return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" ' +
      'stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + ICONS[name] + "</svg>";
  }

  // ---------- utilità ----------
  function mxid(p) { return (p.name || p.identity || "").split("|")[0]; }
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
  let listener = null;
  let status = "idle";
  let pin = null;              // chiave del riquadro in evidenza, "grid" per forzare la griglia
  let knownScreens = new Set();
  let stage = null, gridBox = null, mainBox = null, strip = null, parking = null, audioHost = null;
  const tiles = new Map();     // chiave → { el, video, track }
  let renderQueued = false;
  let resizeObs = null;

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

  function snapshot() {
    const lp = room && room.localParticipant;
    return {
      status,
      mic: !!(lp && lp.isMicrophoneEnabled),
      cam: !!(lp && lp.isCameraEnabled),
      screen: !!(lp && lp.isScreenShareEnabled),
      hand: !!(lp && handOf(lp)),
      participants: participants().map((p) => ({
        id: p.identity,
        user: mxid(p),
        name: shortName(mxid(p)),
        local: p === lp,
        mic: !!p.isMicrophoneEnabled,
        cam: !!p.isCameraEnabled,
        screen: !!p.isScreenShareEnabled,
        speaking: !!p.isSpeaking,
        hand: handOf(p),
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

  // ---------- riquadri ----------
  function videoTrack(p, source) {
    const pub = p.getTrackPublication(source);
    if (!pub || !pub.track || pub.isMuted) return null;
    return pub.track;
  }

  function makeTile(key) {
    const el = document.createElement("div");
    el.className = "tile";
    el.dataset.key = key;
    el.innerHTML =
      '<div class="tile-avatar"><span class="tile-initials"></span></div>' +
      '<div class="tile-badges"><span class="tile-hand" title="Mano alzata">' + icon("hand") + "</span></div>" +
      '<div class="tile-actions">' +
      '<button type="button" class="tile-btn" data-act="pin" title="Metti in evidenza">' + icon("pin") + "</button>" +
      '<button type="button" class="tile-btn" data-act="full" title="Schermo intero">' + icon("expand") + "</button>" +
      "</div>" +
      '<div class="tile-label"><span class="tile-mic">' + icon("micOff") + '</span><span class="tile-name"></span></div>';
    el.addEventListener("click", (e) => {
      const act = e.target.closest("[data-act]");
      if (act && act.dataset.act === "full") {
        e.stopPropagation();
        if (document.fullscreenElement) document.exitFullscreen();
        else if (el.requestFullscreen) el.requestFullscreen().catch(() => {});
        return;
      }
      // Clic sul riquadro in evidenza → griglia; su un altro → in evidenza.
      pin = el.classList.contains("main") ? "grid" : key;
      changed();
    });
    el.addEventListener("dblclick", () => {
      if (el.requestFullscreen) el.requestFullscreen().catch(() => {});
    });
    const t = { el, video: null, track: null };
    tiles.set(key, t);
    return t;
  }

  function setVideo(t, track, local, screen) {
    if (t.track === track) return;
    if (t.track) t.track.detach(t.video);
    if (t.video) { t.video.remove(); t.video = null; }
    t.track = track;
    if (track) {
      const v = document.createElement("video");
      v.autoplay = true;
      v.playsInline = true;
      v.muted = true; // l'audio passa dagli elementi <audio> separati
      if (local && !screen) v.classList.add("mirror");
      t.el.prepend(v);
      track.attach(v);
      t.video = v;
    }
  }

  function updateTile(key, p, screen) {
    const t = tiles.get(key) || makeTile(key);
    const lp = room.localParticipant;
    const local = p === lp;
    const track = videoTrack(p, screen ? LivekitClient.Track.Source.ScreenShare : LivekitClient.Track.Source.Camera);
    setVideo(t, track, local, screen);
    const name = shortName(mxid(p));
    const c = t.el.classList;
    c.toggle("screen", screen);
    c.toggle("local", local);
    c.toggle("has-video", !!track);
    c.toggle("speaking", !screen && !!p.isSpeaking && p.isMicrophoneEnabled);
    c.toggle("mic-off", !screen && !p.isMicrophoneEnabled);
    c.toggle("hand", !screen && !!handOf(p));
    const av = t.el.querySelector(".tile-avatar");
    av.style.setProperty("--h", hue(mxid(p)));
    t.el.querySelector(".tile-initials").textContent = initials(mxid(p));
    t.el.querySelector(".tile-name").textContent =
      screen ? "Schermo di " + name + (local ? " (tu)" : "") : name + (local ? " (tu)" : "");
    return t;
  }

  function render() {
    if (!stage) return;
    if (!room) {
      for (const t of tiles.values()) { setVideo(t, null); t.el.remove(); }
      tiles.clear();
      return;
    }
    const order = [];
    const screens = [];
    for (const p of participants()) {
      order.push(updateTile("cam:" + p.identity, p, false));
      if (p.isScreenShareEnabled && videoTrack(p, LivekitClient.Track.Source.ScreenShare)) {
        const key = "screen:" + p.identity;
        // Una nuova condivisione torna in automatico in evidenza.
        if (!knownScreens.has(key)) { knownScreens.add(key); if (pin === "grid") pin = null; }
        screens.push(updateTile(key, p, true));
      }
    }
    for (const k of [...knownScreens]) if (!screens.some((t) => t.el.dataset.key === k)) knownScreens.delete(k);
    const all = [...screens, ...order];
    const live = new Set(all.map((t) => t.el.dataset.key));
    for (const [k, t] of tiles) {
      if (!live.has(k)) { setVideo(t, null); t.el.remove(); tiles.delete(k); }
    }
    if (pin && pin !== "grid" && !tiles.has(pin)) pin = null;

    // In evidenza: il riquadro scelto, altrimenti la prima condivisione schermo.
    let focus = null;
    if (pin && pin !== "grid") focus = tiles.get(pin);
    else if (!pin && screens.length) focus = screens[0];
    if (all.length < 2) focus = null;

    stage.classList.toggle("focus", !!focus);
    for (const t of all) {
      t.el.classList.toggle("main", t === focus);
      t.el.classList.toggle("pinned", t === focus && pin === t.el.dataset.key);
      const parent = focus ? (t === focus ? mainBox : strip) : gridBox;
      if (t.el.parentElement !== parent) parent.appendChild(t.el);
    }
    // Ordine stabile nella griglia / nella striscia.
    for (const t of all) if (t !== focus) t.el.parentElement.appendChild(t.el);
    layoutGrid();
    playAll();
  }

  // Sceglie il numero di colonne che rende i riquadri 16:9 più grandi possibile.
  function layoutGrid() {
    if (!gridBox || stage.classList.contains("focus")) return;
    const n = gridBox.children.length;
    const W = gridBox.clientWidth, H = gridBox.clientHeight;
    if (!n || !W || !H) return;
    const gap = 8;
    let best = 0;
    for (let cols = 1; cols <= n; cols++) {
      const rows = Math.ceil(n / cols);
      const w = Math.min((W - gap * (cols - 1)) / cols, ((H - gap * (rows - 1)) / rows) * 16 / 9);
      if (w > best) best = w;
    }
    gridBox.style.setProperty("--tile-w", Math.floor(best) + "px");
  }

  function playAll() {
    if (!stage) return;
    for (const v of stage.querySelectorAll("video")) if (v.paused) v.play().catch(() => {});
  }

  function attachAudio(track) {
    if (track.kind !== "audio") return;
    const a = track.attach();
    a.dataset.sid = track.sid;
    audioHost.appendChild(a);
  }

  // ---------- API ----------
  async function join(url, token, opts) {
    opts = opts || {};
    ensureDom();
    const LK = await loadLiveKit();
    if (room) await leave();
    status = "connecting";
    pin = null;
    knownScreens = new Set();
    const r = new LK.Room({ adaptiveStream: true, dynacast: true });
    room = r;
    const E = LK.RoomEvent;
    const guard = (fn) => (...a) => { if (room === r) fn(...a); };
    r.on(E.TrackSubscribed, guard((t) => { attachAudio(t); changed(); }))
      .on(E.TrackUnsubscribed, guard((t) => { t.detach().forEach((e) => e.remove()); changed(); }))
      .on(E.ParticipantConnected, guard(changed))
      .on(E.ParticipantDisconnected, guard(changed))
      .on(E.TrackMuted, guard(changed))
      .on(E.TrackUnmuted, guard(changed))
      .on(E.LocalTrackPublished, guard(changed))
      .on(E.LocalTrackUnpublished, guard(changed))
      .on(E.TrackPublished, guard(changed))
      .on(E.TrackUnpublished, guard(changed))
      .on(E.ActiveSpeakersChanged, guard(changed))
      .on(E.ParticipantAttributesChanged, guard(changed))
      .on(E.Reconnecting, guard(() => { status = "reconnecting"; changed(); }))
      .on(E.Reconnected, guard(() => { status = "connected"; changed(); }))
      .on(E.MediaDevicesError, guard((e) => console.warn("faxCall: dispositivi", e)))
      .on(E.Disconnected, guard(() => { cleanup(); }));
    try {
      await r.connect(url, token);
    } catch (e) {
      if (room === r) { room = null; status = "idle"; }
      throw e;
    }
    status = "connected";
    let warning = null;
    try {
      if (opts.mic !== false) await r.localParticipant.setMicrophoneEnabled(true);
    } catch (e) { warning = "Microfono non disponibile: " + (e.message || e); }
    try {
      if (opts.cam) await r.localParticipant.setCameraEnabled(true);
    } catch (e) { warning = "Camera non disponibile: " + (e.message || e); }
    changed();
    return { warning };
  }

  function cleanup() {
    room = null;
    status = "idle";
    pin = null;
    render();
    if (audioHost) audioHost.innerHTML = "";
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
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
    changed();
    return p.isMicrophoneEnabled;
  }

  async function toggleCam() {
    const p = lp();
    await p.setCameraEnabled(!p.isCameraEnabled);
    changed();
    return p.isCameraEnabled;
  }

  async function toggleScreen() {
    const p = lp();
    try {
      await p.setScreenShareEnabled(!p.isScreenShareEnabled, { audio: true, selfBrowserSurface: "exclude" });
    } catch (e) {
      // L'utente ha chiuso il selettore della condivisione: non è un errore.
      if (e && (e.name === "NotAllowedError" || e.name === "AbortError")) return p.isScreenShareEnabled;
      throw e;
    }
    changed();
    return p.isScreenShareEnabled;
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
    setTimeout(() => { layoutGrid(); playAll(); }, 0);
    return true;
  }

  function unmount(slotId) {
    if (!stage) return true;
    const parent = stage.parentElement;
    if (parent && (!slotId || parent.id === slotId)) parking.appendChild(stage);
    return true;
  }

  function showGrid() { pin = "grid"; changed(); }

  // Un solo ascoltatore alla volta: l'app lo reimposta a ogni ingresso.
  function subscribe(cb) {
    listener = cb;
    emit();
  }

  window.faxCall = {
    join, leave, toggleMic, toggleCam, toggleScreen, toggleHand, lowerHand,
    mount, unmount, showGrid, subscribe, state: () => (room ? snapshot() : { status }),
  };
})();
