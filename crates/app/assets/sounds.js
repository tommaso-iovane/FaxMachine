// Suoni dell'app (suoneria delle chiamate e avviso dei messaggi) e notifiche di sistema.
//
// I suoni sono sintetizzati con WebAudio: niente file audio da scaricare o da licenziare.
// I browser avviano l'audio solo dopo un gesto dell'utente, quindi il contesto si crea (o
// si sblocca) al primo clic o tasto; prima di allora i suoni vengono saltati in silenzio.
//
// Preferenze per dispositivo in localStorage (`fax-sound-prefs`):
//   calls: true|false                 suoneria delle chiamate
//   cues: true|false                  suoni delle azioni in chiamata (microfono, chi entra…)
//   messages: "all"|"direct"|"none"   avviso dei messaggi (direct = DM e menzioni)
//   system: true|false                notifiche di sistema quando l'app non è in primo piano
(function () {
  const PREFS_KEY = "fax-sound-prefs";
  const DEFAULTS = { calls: true, cues: true, messages: "direct", system: false };

  function prefs() {
    let saved = {};
    try { saved = JSON.parse(localStorage.getItem(PREFS_KEY) || "{}") || {}; } catch (_) {}
    return Object.assign({}, DEFAULTS, saved);
  }

  async function setPrefs(p) {
    const next = Object.assign(prefs(), p || {});
    // Le notifiche di sistema vanno chieste al browser al momento dell'attivazione.
    if (next.system && "Notification" in window && Notification.permission !== "granted") {
      try {
        // Le WebKit più vecchie (WebKitGTK) conoscono solo la forma con callback.
        const res = await new Promise((resolve) => {
          const r = Notification.requestPermission(resolve);
          if (r && r.then) r.then(resolve, () => resolve("denied"));
        });
        if (res !== "granted" && Notification.permission !== "granted") next.system = false;
      } catch (_) { next.system = false; }
    }
    try { localStorage.setItem(PREFS_KEY, JSON.stringify(next)); } catch (_) {}
    return next;
  }

  // ---------- audio ----------

  let ctx = null;
  function audio() {
    if (!ctx) {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return null;
      try { ctx = new AC(); } catch (_) { return null; }
    }
    if (ctx.state === "suspended") ctx.resume().catch(() => {});
    return ctx.state === "running" ? ctx : null;
  }
  // Sblocco dell'audio al primo gesto dell'utente.
  const unlock = () => { audio(); };
  window.addEventListener("pointerdown", unlock, { capture: true });
  window.addEventListener("keydown", unlock, { capture: true });

  // Una nota «a campana»: attacco rapido e decadimento esponenziale, con un'armonica
  // leggera per un timbro simile a una marimba.
  function note(ac, freq, at, dur, gain) {
    const out = ac.createGain();
    out.gain.setValueAtTime(0.0001, at);
    out.gain.exponentialRampToValueAtTime(gain, at + 0.012);
    out.gain.exponentialRampToValueAtTime(0.0001, at + dur);
    out.connect(ac.destination);
    for (const [mult, g] of [[1, 1], [2.01, 0.18], [3.98, 0.06]]) {
      const o = ac.createOscillator();
      const og = ac.createGain();
      o.type = "sine";
      o.frequency.value = freq * mult;
      og.gain.value = g;
      o.connect(og).connect(out);
      o.start(at);
      o.stop(at + dur + 0.05);
    }
  }

  // Avviso di un messaggio: due note brevi ascendenti.
  function chime() {
    const ac = audio();
    if (!ac) return false;
    const t = ac.currentTime + 0.01;
    note(ac, 880, t, 0.35, 0.16);
    note(ac, 1318.5, t + 0.09, 0.45, 0.13);
    return true;
  }

  // Suoni brevi delle azioni in chiamata: [frequenza, ritardo] di ogni nota. Salgono quando
  // qualcosa si accende o qualcuno entra, scendono nel caso opposto. Più bassi degli
  // avvisi: si sentono mentre qualcuno parla.
  const CUES = {
    "join": [[523.25, 0], [659.25, 0.08], [783.99, 0.16]],
    "leave": [[783.99, 0], [659.25, 0.08], [523.25, 0.16]],
    "peer-join": [[587.33, 0], [880, 0.09]],
    "peer-leave": [[880, 0], [587.33, 0.09]],
    "mic-on": [[659.25, 0], [830.61, 0.06]],
    "mic-off": [[659.25, 0], [493.88, 0.06]],
    "audio-on": [[440, 0], [659.25, 0.06], [880, 0.12]],
    "audio-off": [[880, 0], [659.25, 0.06], [440, 0.12]],
    "screen-on": [[698.46, 0], [1046.5, 0.1]],
    "screen-off": [[1046.5, 0], [698.46, 0.1]],
    "hand": [[987.77, 0], [987.77, 0.13]],
  };
  function cue(name) {
    const seq = CUES[name];
    if (!seq || !prefs().cues) return false;
    const ac = audio();
    if (!ac) return false;
    const t = ac.currentTime + 0.01;
    for (const [f, dt] of seq) note(ac, f, t + dt, 0.22, 0.07);
    return true;
  }

  // Suoneria: arpeggio ripetuto ogni 2,4 s finché non si chiama stopRing().
  let ringTimer = null;
  function ringOnce() {
    const ac = audio();
    if (!ac) return;
    const t = ac.currentTime + 0.01;
    const seq = [659.25, 783.99, 1046.5, 783.99, 1046.5, 1318.5];
    seq.forEach((f, i) => note(ac, f, t + i * 0.13, 0.5, 0.2));
  }
  function ring() {
    stopRing();
    ringOnce();
    ringTimer = setInterval(ringOnce, 2400);
    return true;
  }
  function stopRing() {
    if (ringTimer) clearInterval(ringTimer);
    ringTimer = null;
    return true;
  }

  // ---------- notifiche di sistema ----------

  // L'app è davanti all'utente. Sul desktop una finestra coperta da un'altra non è
  // `hidden` (lo diventa solo se ridotta a icona), quindi conta anche il focus.
  function foreground() {
    return !document.hidden && (typeof document.hasFocus !== "function" || document.hasFocus());
  }

  // Mostra una notifica solo se l'app non è in primo piano e l'utente l'ha permessa.
  // Il clic riporta in primo piano la finestra.
  function systemNotify(title, body, tag) {
    if (!prefs().system || !("Notification" in window)) return false;
    if (Notification.permission !== "granted" || foreground()) return false;
    try {
      const n = new Notification(title, { body, tag: tag || undefined, silent: true });
      n.onclick = () => { window.focus(); n.close(); };
      return true;
    } catch (_) { return false; }
  }

  // Un messaggio da segnalare: `kind` è "dm", "mention" o "room". `inView`: la stanza è
  // quella aperta, quindi si avvisa solo se la finestra non è visibile.
  function message(kind, title, body, tag, inView) {
    if (inView && foreground()) return false;
    const p = prefs();
    const wanted = p.messages === "all" || (p.messages === "direct" && kind !== "room");
    if (!wanted) return false;
    chime();
    systemNotify(title, body, tag);
    return true;
  }

  // Una chiamata in arrivo: `ringing` = suoneria continua (messaggi diretti), altrimenti
  // un solo avviso (chiamata avviata in una stanza).
  function incoming(ringing, title, body, tag) {
    if (!prefs().calls) return false;
    if (ringing) ring(); else chime();
    systemNotify(title, body, tag);
    return true;
  }

  function supportsSystem() { return "Notification" in window; }

  window.faxSound = { prefs, setPrefs, chime, cue, ring, stopRing, message, incoming, supportsSystem };
})();
