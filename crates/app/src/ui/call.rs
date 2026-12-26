//! Videochiamate della stanza su LiveKit (SFU), con un modello simile a Discord:
//!
//! - la chiamata è globale (`Store::call`), non legata alla scheda: si può
//!   navigare tra stanze e schede senza uscire, e il pannello [`CallDock`]
//!   nella barra laterale permette di silenziarsi, tornare alla chiamata o uscire;
//! - il media è gestito da `assets/call.js` (livekit-client), che possiede la
//!   griglia dei video e la aggancia alla vista quando è visibile;
//! - nella vista si può alzare la mano, vedere i partecipanti e usare la chat
//!   della stanza senza lasciare la chiamata.
use dioxus::{core::spawn_forever, prelude::*};
use futures::StreamExt;
use serde::{Deserialize, Serialize};

use crate::{
    matrix::ItemKind,
    shortcuts::{Action, SHORTCUTS, Shortcuts},
    store::{Store, View},
    ui::{
        chat::Chat,
        files::EnableService,
        icons::{Avatar, Icon},
        invite::InviteLinkCard,
        short_name,
    },
};

/// Id del segnaposto in cui `call.js` aggancia la griglia dei video.
const SLOT_ID: &str = "fax-call-slot";

// ---------- stato ----------

/// Un partecipante come lo descrive `call.js` (o il motore nativo, `rtc`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Participant {
    pub id: String,
    pub user: String,
    pub name: String,
    pub local: bool,
    pub mic: bool,
    pub cam: bool,
    pub screen: bool,
    pub speaking: bool,
    /// Istante (ms) in cui ha alzato la mano, 0 se abbassata.
    pub hand: f64,
    /// Camera e schermo in alta qualità (attributo `hd` del partecipante).
    pub hd_cam: bool,
    pub hd_screen: bool,
    /// Solo chiamate native: flussi MJPEG locali della camera e dello schermo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cam_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_url: Option<String>,
}

/// Stato del media inviato da `call.js` (o dal motore nativo) a ogni cambiamento.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MediaState {
    /// `connecting`, `connected`, `reconnecting` o `idle` (chiamata terminata).
    pub status: String,
    pub mic: bool,
    pub cam: bool,
    pub screen: bool,
    pub hand: bool,
    /// Audio della chiamata spento: non si sente nessuno.
    pub deaf: bool,
    pub participants: Vec<Participant>,
    /// Qualità della propria connessione secondo il server: `excellent`, `good`,
    /// `poor`, `lost`, oppure vuota se non ancora nota.
    pub quality: String,
    /// Ping verso il server delle chiamate, in ms (0 = sconosciuto).
    pub rtt: u32,
    /// Alta qualità (1080p) scelta per questa chiamata: camera e condivisione schermo.
    pub hd_cam: bool,
    pub hd_screen: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Panel {
    #[default]
    None,
    Chat,
    People,
}

/// Chiamata in corso (al massimo una alla volta).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CallSession {
    /// Stanza della chiamata; `None` se non si è in chiamata.
    pub room_id: Option<String>,
    pub connecting: bool,
    pub media: MediaState,
    pub started_ms: u64,
    /// Pannello laterale aperto nella vista chiamata.
    pub panel: Panel,
    /// Ultimo messaggio di chat visto dal pannello, per il contatore dei non letti.
    pub chat_seen_ms: u64,
    /// Avviso temporaneo (id, testo), es. «Anna ha alzato la mano».
    pub notice: Option<(u64, String)>,
    /// Generazione: invalida i task di una chiamata precedente.
    generation: u64,
}

impl CallSession {
    pub fn is_in(&self, room_id: &str) -> bool {
        self.room_id.as_deref() == Some(room_id)
    }

    /// Stanza della chiamata, se si è collegati.
    pub fn ready_room(&self) -> Option<String> {
        self.room_id
            .clone()
            .filter(|_| !self.connecting && self.media.status == "connected")
    }

    fn reset(&mut self) {
        *self = CallSession {
            generation: self.generation + 1,
            ..Default::default()
        };
    }
}

// ---------- utilità ----------

/// `"Silenzia (Ctrl+Maiusc+M)"`, o solo l'etichetta se la scorciatoia è disattivata.
fn with_shortcut(label: &str, shortcut: &str) -> String {
    if shortcut.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({shortcut})")
    }
}

fn hint(label: &str, keys: &Shortcuts, a: Action) -> String {
    with_shortcut(label, &keys.label(a))
}

pub(crate) async fn js(code: &str) -> Result<serde_json::Value, String> {
    document::eval(code).await.map_err(|e| match e {
        document::EvalError::InvalidJs(s) | document::EvalError::Communication(s) => js_message(&s),
        other => other.to_string(),
    })
}

/// Riduce l'errore JS (che può includere stack e prefissi) al solo messaggio.
fn js_message(raw: &str) -> String {
    let line = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or(raw);
    let msg = line.rsplit("Error: ").next().unwrap_or(line);
    msg.trim().trim_matches('"').to_string()
}

pub(crate) async fn sleep_ms(ms: u32) {
    let _ = js(&format!(
        "await new Promise(r => setTimeout(r, {ms})); return 0;"
    ))
    .await;
}

fn now_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

fn format_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Sceglie tra due stringhe statiche (in `rsx!` un `if` tra letterali diventa `String`).
fn pick(cond: bool, yes: &'static str, no: &'static str) -> &'static str {
    if cond { yes } else { no }
}

fn room_name(store: &Store, room_id: &str) -> String {
    let rooms = store.rooms.read();
    let Some(r) = rooms.iter().find(|r| r.room_id == room_id) else {
        return "Chiamata".into();
    };
    // Canale vocale: «Stanza · canale», come nel pannello vocale di Discord.
    match r
        .parent
        .as_ref()
        .and_then(|p| rooms.iter().find(|x| &x.room_id == p))
    {
        Some(p) => format!("{} · {}", p.name, r.name),
        None => r.name.clone(),
    }
}

// ---------- azioni ----------

/// Entra nella chiamata della stanza (uscendo da un'eventuale altra chiamata).
///
/// Il token si chiede prima di cambiare stato, così gli errori (es. servizio
/// non membro) restano alla lobby; la connessione vera e propria gira in un
/// task `spawn_forever`, perché la lobby che l'ha avviata viene smontata
/// appena la chiamata passa in «connessione».
pub async fn join_call(store: Store, room_id: String, mic: bool, cam: bool) -> anyhow::Result<()> {
    // Senza webcam la preferenza «camera accesa all'ingresso» non vale.
    let cam = cam && *store.has_camera.peek();
    let api = store.api();
    let token = api.call_token(&room_id).await?;
    // Chi apre una chiamata vuota avvisa gli altri membri (squillo nei messaggi diretti).
    // Se LiveKit non risponde la lista è vuota: meglio un avviso in più che nessuno.
    let me = store
        .client
        .peek()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    let alone = api
        .call_participants(&room_id)
        .await
        .map(|users| users.iter().all(|u| *u == me))
        .unwrap_or(true);
    crate::notify::dismiss(store);
    spawn_forever(connect(store, room_id.clone(), token, mic, cam));
    // Come su Discord, entrare in un canale vocale non avvisa nessuno: chi vuole vede
    // dalla barra laterale chi c'è.
    let voice = store
        .rooms
        .peek()
        .iter()
        .any(|r| r.voice.contains(&room_id));
    if alone && !voice {
        let dm = store
            .rooms
            .peek()
            .iter()
            .any(|r| r.room_id == room_id && r.dm.is_some());
        spawn_forever(async move {
            let Some(client) = store.client.peek().clone() else {
                return;
            };
            if let Ok(room) = crate::matrix::room(&client, &room_id)
                && let Err(e) = crate::matrix::send_call_notify(&room, dm).await
            {
                tracing::warn!("avviso di chiamata non inviato: {e:#}");
            }
        });
    }
    Ok(())
}

/// Entra nella chiamata con microfono e camera delle impostazioni (come la lobby).
pub async fn join_with_prefs(store: Store, room_id: String) -> anyhow::Result<()> {
    let p = js("return window.faxCall ? window.faxCall.prefs() : null")
        .await
        .unwrap_or_default();
    let mic = p["joinMic"].as_bool().unwrap_or(true);
    let cam = p["joinCam"].as_bool().unwrap_or(false);
    join_call(store, room_id, mic, cam).await
}

/// Entra col microfono delle impostazioni e la camera scelta dal tasto
/// (chiamata vocale o videochiamata nei messaggi diretti, come su Discord).
pub async fn join_with_camera(store: Store, room_id: String, cam: bool) -> anyhow::Result<()> {
    let p = js("return window.faxCall ? window.faxCall.prefs() : null")
        .await
        .unwrap_or_default();
    let mic = p["joinMic"].as_bool().unwrap_or(true);
    join_call(store, room_id, mic, cam).await
}

async fn connect(mut store: Store, room_id: String, t: shared::CallToken, mic: bool, cam: bool) {
    let generation = {
        let mut c = store.call.write();
        let panel = c.panel;
        c.reset();
        c.room_id = Some(room_id);
        c.connecting = true;
        c.panel = panel;
        c.chat_seen_ms = now_ms();
        c.generation
    };
    let res = backend::join(t, mic, cam).await;
    if store.call.peek().generation != generation {
        // Nel frattempo l'utente è uscito o è entrato in un'altra chiamata.
        return;
    }
    match res {
        Err(e) => {
            store.call.write().reset();
            store.set_error(format!("Connessione alla chiamata fallita: {e}"));
        }
        Ok(warning) => {
            if let Some(w) = warning {
                store.set_error(w);
            }
            {
                let mut c = store.call.write();
                c.connecting = false;
                c.started_ms = now_ms();
            }
            #[cfg(all(feature = "desktop", target_os = "linux"))]
            if let Some(rid) = store.call.peek().room_id.clone() {
                spawn_forever(crate::ui::soundboard::forward_native(store, rid));
            }
            listen(store, generation).await;
        }
    }
}

/// Riceve gli aggiornamenti di stato da `call.js` finché la chiamata è attiva.
async fn listen(mut store: Store, generation: u64) {
    let mut states = backend::states();
    let mut first = true;
    while let Some(st) = states.next().await {
        if store.call.peek().generation != generation {
            break;
        }
        if st.status == "idle" {
            store.call.write().reset();
            play_cue("leave");
            break;
        }
        if first {
            play_cue("join");
        } else if let Some(c) = cues(&store.call.peek().media, &st).first() {
            // Uno solo per volta: più cambi insieme sarebbero un accordo confuso.
            play_cue(c);
        }
        let prev = store.call.peek().media.participants.clone();
        let mut notices = Vec::new();
        if !first {
            let raised: Vec<_> = st
                .participants
                .iter()
                .filter(|p| !p.local && p.hand > 0.0)
                .filter(|p| !prev.iter().any(|q| q.id == p.id && q.hand > 0.0))
                .map(|p| p.name.clone())
                .collect();
            if !raised.is_empty() {
                notices.push(format!("✋ {} ha alzato la mano", raised.join(", ")));
            }
            let joined: Vec<_> = st
                .participants
                .iter()
                .filter(|p| !prev.iter().any(|q| q.user == p.user))
                .map(|p| p.name.clone())
                .collect();
            if !joined.is_empty() {
                notices.push(format!("{} è entrato nella chiamata", joined.join(", ")));
            }
            let left: Vec<_> = prev
                .iter()
                .filter(|p| !st.participants.iter().any(|q| q.user == p.user))
                .map(|p| p.name.clone())
                .collect();
            if !left.is_empty() {
                notices.push(format!("{} ha lasciato la chiamata", left.join(", ")));
            }
        }
        first = false;
        store.call.write().media = st;
        if !notices.is_empty() {
            notify(store, notices.join(" · "));
        }
    }
}

/// Suoni (di `sounds.js`) da fare quando lo stato della chiamata passa da `old` a `new`.
/// Con l'audio spento restano solo quelli delle proprie azioni.
fn cues(old: &MediaState, new: &MediaState) -> Vec<&'static str> {
    let mut out = Vec::new();
    // Riconnettendosi i partecipanti spariscono e tornano: non è entrato né uscito nessuno.
    if old.status != "connected" || new.status != "connected" {
        return out;
    }
    let mut on_off = |was: bool, is: bool, on: &'static str, off: &'static str| {
        if was != is {
            out.push(if is { on } else { off });
        }
    };
    on_off(!old.deaf, !new.deaf, "audio-on", "audio-off");
    on_off(old.mic, new.mic, "mic-on", "mic-off");
    on_off(old.screen, new.screen, "screen-on", "screen-off");
    on_off(old.hand, new.hand, "hand", "");
    out.retain(|c| !c.is_empty());
    if new.deaf {
        return out;
    }
    let others = |st: &MediaState| -> Vec<Participant> {
        let l = st.participants.iter().filter(|p| !p.local);
        l.cloned().collect()
    };
    let (was, is) = (others(old), others(new));
    let missing = |a: &[Participant], b: &[Participant]| {
        a.iter().any(|p| !b.iter().any(|q| q.user == p.user))
    };
    if missing(&is, &was) {
        out.push("peer-join");
    }
    if missing(&was, &is) {
        out.push("peer-leave");
    }
    // Di chi c'era già: chi entra con lo schermo condiviso ha già il suo suono.
    let started = |f: fn(&Participant) -> bool| {
        is.iter()
            .any(|p| f(p) && was.iter().any(|q| q.id == p.id && !f(q)))
    };
    if started(|p| p.screen) {
        out.push("screen-on");
    }
    if started(|p| p.hand > 0.0) {
        out.push("hand");
    }
    out
}

fn play_cue(name: &str) {
    document::eval(&format!("window.faxSound && window.faxSound.cue('{name}')"));
}

fn notify(mut store: Store, text: String) {
    let id = now_ms();
    store.call.write().notice = Some((id, text));
    spawn_forever(async move {
        sleep_ms(4500).await;
        if store.call.peek().notice.as_ref().map(|n| n.0) == Some(id) {
            store.call.write().notice = None;
        }
    });
}

/// MXID da quello che si scrive per invitare: `@utente:server`, `utente:server`, `@utente`
/// o `utente` (questi ultimi due sul proprio server).
fn handle_to_mxid(input: &str, my_server: &str) -> Option<String> {
    let h = input.trim().trim_start_matches('@');
    if h.is_empty() || h.chars().any(char::is_whitespace) {
        return None;
    }
    Some(if h.contains(':') {
        format!("@{h}")
    } else {
        format!("@{h}:{my_server}")
    })
}

/// Aggiunge una persona alla chiamata in corso facendola squillare. Chi non è membro
/// della stanza prima viene invitato: entra nella chiamata dopo aver accettato.
pub fn add_to_call(store: Store, user_id: String) {
    let Some(rid) = store.call.peek().room_id.clone() else {
        return;
    };
    spawn_forever(async move {
        let res: anyhow::Result<bool> = async {
            let room = crate::matrix::room(&store.client(), &rid)?;
            let member = crate::matrix::members(&room)
                .await?
                .iter()
                .any(|m| m.user_id == user_id);
            if !member {
                crate::matrix::invite(&room, &user_id).await?;
            }
            crate::matrix::send_call_invite(&room, &user_id).await?;
            Ok(member)
        }
        .await;
        let name = short_name(&user_id);
        match res {
            Ok(true) => notify(store, format!("Squilla a {name}…")),
            Ok(false) => notify(
                store,
                format!("Invito inviato a {name}: entrerà nella chiamata dopo averlo accettato"),
            ),
            Err(e) => store.set_error(format!("Invito non inviato a {name}: {e:#}")),
        }
    });
}

/// Esce dalla chiamata in corso (no-op se non si è in chiamata).
pub async fn leave_call(mut store: Store) {
    if store.call.peek().room_id.is_none() {
        return;
    }
    if store.call.peek().ready_room().is_some() {
        play_cue("leave");
    }
    // Il media si chiude in un task a parte: il reset smonta la vista che ha
    // avviato questo task, e col motore nativo l'uscita può dover attendere una
    // connessione ancora in corso. Lo stato si azzera subito, così «Esci»
    // funziona anche mentre la chiamata è bloccata in «Connessione…».
    spawn_forever(backend::leave());
    store.call.write().reset();
}

/// Ascolta le scorciatoie della chiamata in tutta l'app, anche mentre si scrive in chat.
/// Il listener JS intercetta i tasti solo durante una chiamata (`window.__faxInCall`,
/// aggiornato da [`sync_in_call_flag`]); fuori restano al browser. Le combinazioni
/// (personalizzabili, vedi `crate::shortcuts`) sono in `window.__faxKeys`.
pub async fn listen_shortcuts(store: Store) {
    crate::shortcuts::sync_js();
    let mut ev = document::eval(
        r#"if (window.__faxShortcuts) window.removeEventListener("keydown", window.__faxShortcuts, true);
window.__faxShortcuts = (e) => {
  if (!window.__faxInCall || window.__faxRecording || e.repeat) return;
  const ctrl = e.ctrlKey || e.metaKey;
  const keys = window.__faxKeys || {};
  const k = Object.keys(keys).find((a) => {
    const c = keys[a];
    return c && c.code === e.code && !!c.ctrl === ctrl && !!c.shift === e.shiftKey && !!c.alt === e.altKey;
  });
  if (!k) return;
  e.preventDefault();
  e.stopPropagation();
  dioxus.send(k);
};
window.addEventListener("keydown", window.__faxShortcuts, true);
await new Promise(() => {});"#,
    );
    while let Ok(k) = ev.recv::<String>().await {
        let (in_call, ready) = {
            let c = store.call.peek();
            (c.room_id.is_some(), c.media.status == "connected")
        };
        match k.as_str() {
            "mic" if ready => toggle(store, "toggleMic").await,
            "audio" if ready => toggle(store, "toggleAudio").await,
            "cam" if ready && (*store.has_camera.peek() || store.call.peek().media.cam) => {
                toggle(store, "toggleCam").await
            }
            "leave" if in_call => leave_call(store).await,
            _ => {}
        }
    }
}

/// Dice al listener JS delle scorciatoie se si è in chiamata.
pub fn sync_in_call_flag(in_call: bool) {
    document::eval(&format!("window.__faxInCall = {in_call};"));
}

async fn toggle(store: Store, what: &str) {
    if let Err(e) = backend::toggle(what).await {
        store.set_error(format!("Operazione non riuscita: {e}"));
    }
}

/// Dove gira il media: `livekit-client` nella pagina (web, mobile, desktop
/// non Linux) oppure il motore nativo `rtc` (desktop Linux, dove WebKitGTK non
/// ha WebRTC). In entrambi i casi `call.js` disegna la griglia dei video.
pub(crate) mod backend {
    use super::{MediaState, js};
    use futures::Stream;
    use std::pin::Pin;

    pub async fn join(
        t: shared::CallToken,
        mic: bool,
        cam: bool,
    ) -> Result<Option<String>, String> {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            let prefs = js("return window.faxCall ? window.faxCall.prefs() : null")
                .await
                .ok()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            crate::rtc::join(t.url, t.token, mic, cam, prefs).await
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            let code = format!(
                "return await window.faxCall.join({}, {}, {{ mic: {mic}, cam: {cam} }});",
                serde_json::to_string(&t.url).unwrap_or_default(),
                serde_json::to_string(&t.token).unwrap_or_default(),
            );
            let v = js(&code).await?;
            Ok(v.get("warning")
                .and_then(|w| w.as_str())
                .map(str::to_string))
        }
    }

    /// Flusso degli stati della chiamata. Col motore nativo ogni stato va anche a
    /// `call.js`, che aggiorna i riquadri.
    pub fn states() -> Pin<Box<dyn Stream<Item = MediaState>>> {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            let rx = crate::rtc::subscribe();
            Box::pin(futures::stream::unfold(rx, |mut rx| async move {
                rx.changed().await.ok()?;
                let st = rx.borrow_and_update().clone();
                render(&st);
                Some((st, rx))
            }))
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            let ev = dioxus::prelude::document::eval(
                "window.faxCall.subscribe((s) => { try { dioxus.send(s); } catch (_) {} });\
                 await new Promise(() => {});",
            );
            Box::pin(futures::stream::unfold(ev, |mut ev| async move {
                let st = ev.recv::<MediaState>().await.ok()?;
                Some((st, ev))
            }))
        }
    }

    /// Passa lo stato nativo a `call.js` per disegnare i riquadri.
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    pub fn render(st: &MediaState) {
        let json = serde_json::to_string(st).unwrap_or_else(|_| "null".into());
        dioxus::prelude::document::eval(&format!(
            "window.faxCall && window.faxCall.nativeState({json})"
        ));
    }

    pub async fn leave() {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            crate::rtc::leave().await;
            render(&MediaState {
                status: "idle".into(),
                ..Default::default()
            });
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            let _ = js("return window.faxCall ? await window.faxCall.leave() : true;").await;
        }
    }

    /// `what` è il nome della funzione di `call.js` (`toggleMic`, `toggleCam`…).
    pub async fn toggle(what: &str) -> Result<(), String> {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            use crate::rtc::Toggle;
            let t = match what {
                "toggleMic" => Toggle::Mic,
                "toggleAudio" => Toggle::Audio,
                "toggleCam" => Toggle::Cam,
                "toggleScreen" => Toggle::Screen,
                "toggleHand" => Toggle::Hand,
                other => return Err(format!("azione sconosciuta: {other}")),
            };
            crate::rtc::toggle(t).await.map(|_| ())
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            js(&format!("return await window.faxCall.{what}();"))
                .await
                .map(|_| ())
        }
    }

    /// Dispositivi disponibili, nella forma di `faxCall.devices()`.
    pub async fn devices(ask: bool) -> Result<serde_json::Value, String> {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            let _ = ask;
            Ok(crate::rtc::devices().await)
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            js(&format!(
                "return window.faxCall ? await window.faxCall.devices({ask}) : {{ supported: false }}"
            ))
            .await
        }
    }

    /// Alta qualità di camera e schermo per la chiamata in corso. `Ok(Some(avviso))` se
    /// un video non è ripartito dopo il cambio.
    pub async fn set_quality(cam: bool, screen: bool) -> Result<Option<String>, String> {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        {
            crate::rtc::set_quality(crate::rtc::Quality { cam, screen }).await
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            let v = js(&format!(
                "return await window.faxCall.setQuality({{ cam: {cam}, screen: {screen} }});"
            ))
            .await?;
            Ok(v.get("warning")
                .and_then(|w| w.as_str())
                .map(str::to_string))
        }
    }

    /// Salva le preferenze (localStorage via `call.js`) e le applica alla chiamata.
    pub async fn set_prefs(json: &str) -> Result<(), String> {
        let v = js(&format!("return await window.faxCall.setPrefs({json})")).await?;
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        if let Ok(p) = serde_json::from_value(v) {
            crate::rtc::set_prefs(p);
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        let _ = v;
        Ok(())
    }
}

/// Porta l'utente alla vista della chiamata in corso.
pub fn focus_call(store: Store) {
    let rid = store.call.peek().room_id.clone();
    if let Some(rid) = rid {
        focus_room_call(store, rid);
    }
}

/// Apre la scheda «Chiamata» della stanza `rid` (anche se la connessione, avviata in un
/// altro task, non ha ancora impostato `Store::call`).
pub fn focus_room_call(mut store: Store, rid: String) {
    // Canale vocale: si apre la scheda «Chiamata» della sua stanza.
    let parent = store
        .rooms
        .peek()
        .iter()
        .find(|r| r.voice.contains(&rid))
        .map(|r| r.room_id.clone());
    if let Some(p) = parent {
        crate::ui::shell::open_voice(store, &p, &rid);
        return;
    }
    store.selected.set(Some(rid));
    store.view.set(View::Rooms);
    store.call_focus.set(true);
}

// ---------- componenti di supporto ----------

/// Icone usate solo qui (tracciati Lucide, ISC).
#[component]
fn CallIcon(name: &'static str) -> Element {
    let path = match name {
        "hand" => {
            r#"<path d="M18 11V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2"/><path d="M14 10V4a2 2 0 0 0-2-2a2 2 0 0 0-2 2v2"/><path d="M10 10.5V6a2 2 0 0 0-2-2a2 2 0 0 0-2 2v8"/><path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15"/>"#
        }
        "phone-off" => {
            r#"<path d="M10.1 13.9a14 14 0 0 0 3.732 2.668 1 1 0 0 0 1.213-.303l.355-.465A2 2 0 0 1 17 15h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2 18 18 0 0 1-12.728-5.272"/><path d="M22 2 2 22"/><path d="M4.76 13.582A18 18 0 0 1 2 4a2 2 0 0 1 2-2h3a2 2 0 0 1 2 2v3a2 2 0 0 1-.8 1.6l-.468.351a1 1 0 0 0-.292 1.233 14 14 0 0 0 .244.473"/>"#
        }
        "arrow-up-right" => r#"<path d="M7 7h10v10"/><path d="M7 17 17 7"/>"#,
        _ => "",
    };
    let svg = format!(
        r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{path}</svg>"#
    );
    rsx! { span { class: "icon", dangerous_inner_html: svg } }
}

/// Qualità della connessione come le tacche di Discord: 3 tacche verdi (ottima),
/// 2 (buona), 1 arancione (scarsa), rossa se persa. Il ping è nel suggerimento.
#[component]
fn SignalBars(quality: String, rtt: u32, #[props(default)] show_ping: bool) -> Element {
    let (level, cls, label) = match quality.as_str() {
        "excellent" => (3, "excellent", "ottima"),
        "good" => (2, "good", "buona"),
        "poor" => (1, "poor", "scarsa"),
        "lost" => (0, "lost", "persa"),
        _ => (3, "unknown", "in misurazione"),
    };
    let ping = if rtt > 0 {
        format!(" · ping {rtt} ms")
    } else {
        String::new()
    };
    let title = format!("Connessione {label}{ping}");
    let bar = |i: u32, h: u32| {
        let x = 1 + (i - 1) * 5;
        let y = 14 - h;
        let on = if i <= level { "on" } else { "" };
        rsx! { rect { class: "{on}", x: "{x}", y: "{y}", width: "3", height: "{h}", rx: "1" } }
    };
    rsx! {
        span { class: "signal {cls}", title: "{title}", role: "img", aria_label: "{title}",
            svg { view_box: "0 0 15 14", "aria-hidden": "true",
                {bar(1, 5)}
                {bar(2, 9)}
                {bar(3, 13)}
            }
            if show_ping && rtt > 0 { span { class: "signal-ping", "{rtt} ms" } }
        }
    }
}

/// Durata della chiamata, aggiornata ogni secondo.
#[component]
fn CallTimer(since: u64) -> Element {
    let mut now = use_signal(now_ms);
    use_future(move || async move {
        loop {
            sleep_ms(1000).await;
            now.set(now_ms());
        }
    });
    let elapsed = if since == 0 {
        0
    } else {
        now().saturating_sub(since)
    };
    rsx! { span { class: "call-timer", "{format_duration(elapsed)}" } }
}

/// Pulsante della barra dei controlli.
#[component]
fn Ctl(
    label: String,
    /// `""`, `"on"` (attivo, evidenziato), `"off"` (disattivato, rosso) o `"danger"`.
    #[props(default)]
    state: &'static str,
    #[props(default)] badge: usize,
    #[props(default)] disabled: bool,
    /// Scorciatoia da tastiera, mostrata nel suggerimento.
    #[props(default)]
    shortcut: String,
    onclick: EventHandler<()>,
    children: Element,
) -> Element {
    let title = with_shortcut(&label, &shortcut);
    rsx! {
        button { r#type: "button", class: "ctl {state}", title: "{title}", aria_label: "{label}",
            disabled, onclick: move |_| onclick.call(()),
            span { class: "ctl-icon",
                {children}
                if badge > 0 { span { class: "ctl-badge", if badge > 99 { "99+" } else { "{badge}" } } }
            }
            span { class: "ctl-label", "{label}" }
        }
    }
}

// ---------- vista della scheda «Chiamata» ----------

#[component]
pub fn CallPanel(room_id: String) -> Element {
    let store = use_context::<Store>();
    if store.call.read().is_in(&room_id) {
        rsx! { CallView { room_id } }
    } else {
        rsx! { CallLobby { room_id } }
    }
}

/// Anteprima prima di entrare: chi è già dentro, microfono e camera iniziali.
#[component]
fn CallLobby(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut need_service = use_signal(|| false);
    let mut mic = use_signal(|| true);
    let mut cam = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut inside = use_signal(Vec::<String>::new);
    // Microfono e camera iniziali dalle impostazioni delle chiamate.
    use_hook(move || {
        spawn(async move {
            if let Ok(p) = js("return window.faxCall ? window.faxCall.prefs() : null").await
                && p.is_object()
            {
                mic.set(p["joinMic"].as_bool().unwrap_or(true));
                cam.set(p["joinCam"].as_bool().unwrap_or(false));
            }
        });
    });

    // Chi è in chiamata ora: aggiornato ogni 5 secondi finché la vista è aperta.
    let rid = room_id.clone();
    use_future(move || {
        let rid = rid.clone();
        async move {
            loop {
                if let Some(api) = store.api.peek().clone()
                    && let Ok(users) = api.call_participants(&rid).await
                    && *inside.peek() != users
                {
                    inside.set(users);
                }
                sleep_ms(5000).await;
            }
        }
    });

    let other = store
        .call
        .read()
        .room_id
        .clone()
        .filter(|r| *r != room_id)
        .map(|r| room_name(&store, &r));

    let rid = room_id.clone();
    let join = move |_| {
        let rid = rid.clone();
        spawn(async move {
            busy.set(true);
            if let Err(e) = join_call(store, rid, mic(), cam()).await {
                let msg = format!("{e:#}");
                if msg.contains("non è membro") {
                    need_service.set(true);
                } else {
                    store.set_error(msg);
                }
            }
            busy.set(false);
        });
    };

    let has_camera = *store.has_camera.read();
    let people = inside();
    let n = people.len();
    let shown: Vec<_> = people.iter().take(6).cloned().collect();

    rsx! {
        div { class: "call-lobby",
            div { class: "lobby-card",
                if need_service() {
                    EnableService { room_id: room_id.clone(), on_done: move |_| need_service.set(false) }
                }
                h2 { if n > 0 { "Chiamata in corso" } else { "Chiamata della stanza" } }
                if n == 0 {
                    p { class: "muted", "Nessuno è in chiamata. Entra per primo: gli altri membri vedranno che la chiamata è attiva." }
                } else {
                    div { class: "lobby-people",
                        div { class: "avatar-stack",
                            for u in shown.iter() {
                                Avatar { key: "{u}", seed: u.clone(), label: u.clone(), size: "md" }
                            }
                            if n > shown.len() { span { class: "avatar-more", "+{n - shown.len()}" } }
                        }
                        p { class: "muted",
                            {shown.iter().map(|u| short_name(u)).collect::<Vec<_>>().join(", ")}
                            if n > shown.len() { " e altri {n - shown.len()}" }
                            if n == 1 { " è in chiamata" } else { " sono in chiamata" }
                        }
                    }
                }
                if let Some(other) = other {
                    div { class: "lobby-warning",
                        Icon { name: "alert" }
                        span { "Sei già in chiamata in «{other}». Entrando qui lascerai quella chiamata." }
                    }
                }
                div { class: "lobby-prefs",
                    button { r#type: "button", class: if mic() { "pref on" } else { "pref" },
                        aria_pressed: "{mic()}", onclick: move |_| mic.toggle(),
                        Icon { name: pick(mic(), "mic", "mic-off") }
                        span { if mic() { "Microfono attivo" } else { "Microfono spento" } }
                    }
                    // Senza webcam il pulsante non serve (e la camera resta spenta).
                    if has_camera {
                        button { r#type: "button", class: if cam() { "pref on" } else { "pref" },
                            aria_pressed: "{cam()}", onclick: move |_| cam.toggle(),
                            Icon { name: pick(cam(), "video", "video-off") }
                            span { if cam() { "Camera attiva" } else { "Camera spenta" } }
                        }
                    }
                }
                button { class: "btn primary lg", disabled: busy(), onclick: join,
                    if busy() { Icon { name: "loader", class: "spin" } "Connessione…" }
                    else { Icon { name: "phone" } if n > 0 { "Partecipa" } else { "Avvia la chiamata" } }
                }
                p { class: "hint", "Puoi continuare a usare l'app durante la chiamata: resta attiva finché non premi «Esci»." }
            }
        }
    }
}

/// Vista della chiamata in corso: griglia, controlli e pannello laterale.
#[component]
fn CallView(room_id: String) -> Element {
    let mut store = use_context::<Store>();

    // La griglia dei video appartiene a call.js: la si aggancia qui e la si
    // parcheggia quando la vista sparisce, senza interrompere la chiamata.
    use_hook(move || store.call_view.set(true));
    use_drop(move || {
        store.call_view.set(false);
        document::eval(&format!(
            "window.faxCall && window.faxCall.unmount('{SLOT_ID}')"
        ));
    });

    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();

    // Messaggi arrivati mentre il pannello chat era chiuso.
    let call = store.call.read().clone();
    let (latest, unread) = store
        .timelines
        .read()
        .get(&room_id)
        .map(|l| {
            let msgs = l
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::Message { .. }) && i.sender != me);
            let latest = l.iter().map(|i| i.ts).max().unwrap_or(0);
            (latest, msgs.filter(|i| i.ts > call.chat_seen_ms).count())
        })
        .unwrap_or((0, 0));
    if call.panel == Panel::Chat && latest > call.chat_seen_ms {
        // Aggiornamento fuori dal render.
        spawn(async move {
            let mut c = store.call.write();
            if c.chat_seen_ms < latest {
                c.chat_seen_ms = latest;
            }
        });
    }
    let unread = if call.panel == Panel::Chat { 0 } else { unread };

    let m = &call.media;
    let keys = SHORTCUTS.read().clone();
    let status = if call.connecting {
        ("connecting", "Connessione…")
    } else if m.status == "reconnecting" {
        ("reconnecting", "Riconnessione…")
    } else {
        ("connected", "In chiamata")
    };
    let count = m.participants.len();
    let hands = m.participants.iter().filter(|p| p.hand > 0.0).count();
    let ready = !call.connecting;
    let has_camera = *store.has_camera.read();
    let mut sb_open = use_signal(|| false);
    let mut fx_open = use_signal(|| false);
    // Spegnendo la webcam il pannello degli effetti si chiude (il pulsante sparisce).
    use_effect(move || {
        if !store.call.read().media.cam && *fx_open.peek() {
            fx_open.set(false);
        }
    });
    let mut hd_open = use_signal(|| false);
    let mut set_panel = move |p: Panel| {
        let mut c = store.call.write();
        c.panel = if c.panel == p { Panel::None } else { p };
    };

    rsx! {
        div { class: if call.panel == Panel::None { "call-view" } else { "call-view with-side" },
            div { class: "call-main",
                div { class: "call-topbar",
                    span { class: "call-status {status.0}", span { class: "status-dot" } "{status.1}" }
                    if ready { CallTimer { since: call.started_ms } }
                    if ready { SignalBars { quality: m.quality.clone(), rtt: m.rtt, show_ping: true } }
                    span { class: "call-topbar-spacer" }
                    if hands > 0 {
                        button { r#type: "button", class: "chip hand", title: "Mani alzate",
                            onclick: move |_| store.call.write().panel = Panel::People,
                            CallIcon { name: "hand" } "{hands}"
                        }
                    }
                    button { r#type: "button", class: "chip", title: "Partecipanti",
                        onclick: move |_| set_panel(Panel::People),
                        Icon { name: "users" } "{count}"
                    }
                }
                div { class: "call-stage-wrap",
                    div { id: SLOT_ID, class: "call-slot",
                        onmounted: move |_| {
                            document::eval(&format!("window.faxCall && window.faxCall.mount('{SLOT_ID}')"));
                        },
                    }
                    if call.connecting {
                        div { class: "stage-overlay",
                            Icon { name: "loader", class: "spin" }
                            span { "Connessione alla chiamata…" }
                        }
                    }
                    if let Some((_, text)) = &call.notice {
                        div { class: "call-notice", role: "status", "{text}" }
                    }
                }
                div { class: "call-controls",
                    div { class: "ctl-group",
                        Ctl { label: if m.mic { "Silenzia" } else { "Attiva microfono" },
                            state: pick(m.mic, "", "off"), disabled: !ready, shortcut: keys.label(Action::Mic),
                            onclick: move |_| { spawn(toggle(store, "toggleMic")); },
                            Icon { name: pick(m.mic, "mic", "mic-off") }
                        }
                        Ctl { label: if m.deaf { "Riattiva audio" } else { "Disattiva audio" },
                            state: pick(m.deaf, "off", ""), disabled: !ready, shortcut: keys.label(Action::Audio),
                            onclick: move |_| { spawn(toggle(store, "toggleAudio")); },
                            Icon { name: pick(m.deaf, "headphones-off", "headphones") }
                        }
                        // Senza webcam niente pulsante (resta se la camera è accesa, per spegnerla).
                        if has_camera || m.cam {
                            Ctl { label: if m.cam { "Spegni camera" } else { "Accendi camera" },
                                state: pick(m.cam, "", "off"), disabled: !ready, shortcut: keys.label(Action::Cam),
                                onclick: move |_| { spawn(toggle(store, "toggleCam")); },
                                Icon { name: pick(m.cam, "video", "video-off") }
                            }
                        }
                        Ctl { label: if m.screen { "Interrompi condivisione" } else { "Condividi schermo" },
                            state: pick(m.screen, "on", ""), disabled: !ready,
                            onclick: move |_| { spawn(toggle(store, "toggleScreen")); },
                            Icon { name: pick(m.screen, "screen-off", "screen") }
                        }
                        Ctl { label: if m.hand { "Abbassa la mano" } else { "Alza la mano" },
                            state: pick(m.hand, "on hand", ""), disabled: !ready,
                            onclick: move |_| { spawn(toggle(store, "toggleHand")); },
                            CallIcon { name: "hand" }
                        }
                        div { class: "ctl-anchor",
                            Ctl { label: "Soundboard", state: pick(sb_open(), "on", ""), disabled: !ready,
                                onclick: move |_| { sb_open.toggle(); fx_open.set(false); hd_open.set(false); },
                                Icon { name: "volume" }
                            }
                            if sb_open() {
                                crate::ui::soundboard::Soundboard { room_id: room_id.clone(), on_close: move |_| sb_open.set(false) }
                            }
                        }
                        // Gli effetti valgono per la webcam: il pulsante c'è solo se è accesa.
                        if m.cam {
                            div { class: "ctl-anchor",
                                Ctl { label: "Effetti", state: pick(fx_open(), "on", ""), disabled: !ready,
                                    onclick: move |_| { fx_open.toggle(); sb_open.set(false); hd_open.set(false); },
                                    Icon { name: "sparkles" }
                                }
                                if fx_open() {
                                    CallEffects { cam: m.cam, on_close: move |_| fx_open.set(false) }
                                }
                            }
                        }
                        div { class: "ctl-anchor",
                            Ctl { label: "Qualità HD", state: pick(hd_open() || m.hd_cam || m.hd_screen, "on", ""),
                                disabled: !ready,
                                onclick: move |_| { hd_open.toggle(); sb_open.set(false); fx_open.set(false); },
                                span { class: "ctl-hd", "HD" }
                            }
                            if hd_open() {
                                CallQuality { cam: m.hd_cam, screen: m.hd_screen, on_close: move |_| hd_open.set(false) }
                            }
                        }
                    }
                    div { class: "ctl-group",
                        Ctl { label: "Partecipanti", state: pick(call.panel == Panel::People, "on", ""),
                            badge: hands, onclick: move |_| set_panel(Panel::People),
                            Icon { name: "users" }
                        }
                        Ctl { label: "Chat", state: pick(call.panel == Panel::Chat, "on", ""),
                            badge: unread, onclick: move |_| set_panel(Panel::Chat),
                            Icon { name: "chat" }
                        }
                        Ctl { label: "Esci", state: "danger", shortcut: keys.label(Action::Leave),
                            onclick: move |_| { spawn(leave_call(store)); },
                            CallIcon { name: "phone-off" }
                        }
                    }
                }
            }
            if call.panel != Panel::None {
                aside { class: "call-side",
                    div { class: "call-side-head",
                        div { class: "side-tabs", role: "tablist",
                            button { r#type: "button", role: "tab",
                                class: if call.panel == Panel::Chat { "side-tab active" } else { "side-tab" },
                                onclick: move |_| store.call.write().panel = Panel::Chat,
                                "Chat"
                            }
                            button { r#type: "button", role: "tab",
                                class: if call.panel == Panel::People { "side-tab active" } else { "side-tab" },
                                onclick: move |_| store.call.write().panel = Panel::People,
                                "Persone ({count})"
                            }
                        }
                        button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi pannello",
                            onclick: move |_| store.call.write().panel = Panel::None,
                            Icon { name: "x" }
                        }
                    }
                    div { class: "call-side-body",
                        match call.panel {
                            Panel::Chat => rsx! { Chat { room_id: room_id.clone() } },
                            _ => rsx! { PeopleList { room_id: room_id.clone(), participants: m.participants.clone() } },
                        }
                    }
                }
            }
        }
    }
}

/// Effetti della webcam scelti durante la chiamata: si applicano subito alla camera
/// (`setPrefs` → `applyEffect` sul web, `rtc::effects` sul desktop Linux) e restano
/// salvati come nelle Impostazioni.
/// Alta qualità per questa chiamata (spenta a ogni ingresso): camera a 1080p30 e
/// condivisione schermo a 60 fps (30 in «Testo nitido»), con più banda.
#[component]
fn CallQuality(cam: bool, screen: bool, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    // Valori scelti e non ancora confermati dallo stato del media.
    let mut want = use_signal(|| None::<(bool, bool)>);
    let mut busy = use_signal(|| false);
    let (cur_cam, cur_screen) = want().unwrap_or((cam, screen));
    let mut set = move |c: bool, s: bool| {
        want.set(Some((c, s)));
        busy.set(true);
        // `spawn_forever`: la ripubblicazione deve finire anche se il pannello si chiude.
        spawn_forever(async move {
            match backend::set_quality(c, s).await {
                Ok(Some(w)) => store.set_error(w),
                Ok(None) => {}
                Err(e) => store.set_error(format!("Qualità non cambiata: {e}")),
            }
            want.set(None);
            busy.set(false);
        });
    };
    rsx! {
        div { class: "soundboard call-hd", role: "dialog", aria_label: "Qualità video",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "soundboard-head",
                strong { "Qualità video" }
                if busy() { Icon { name: "loader", class: "spin" } }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| on_close.call(()),
                    Icon { name: "x" }
                }
            }
            div { class: "soundboard-scroll switch-list",
                label { class: "switch-row",
                    span { class: "switch-text",
                        strong { "Webcam HD" }
                        span { class: "muted", "1080p a 30 fps, fino a 5 Mbps in uscita." }
                    }
                    input { r#type: "checkbox", class: "switch", checked: cur_cam, disabled: busy(),
                        onchange: move |e| set(e.checked(), cur_screen) }
                }
                label { class: "switch-row",
                    span { class: "switch-text",
                        strong { "Condivisione schermo HD" }
                        span { class: "muted", "1080p a 60 fps (30 in «Testo nitido»), fino a 8 Mbps in uscita." }
                    }
                    input { r#type: "checkbox", class: "switch", checked: cur_screen, disabled: busy(),
                        onchange: move |e| set(cur_cam, e.checked()) }
                }
                p { class: "muted small",
                    "Vale solo per questa chiamata. Serve una buona connessione: se la banda non basta "
                    "la qualità scende da sola, e chi guarda in un riquadro piccolo riceve comunque "
                    "una versione leggera."
                }
            }
        }
    }
}

#[component]
fn CallEffects(cam: bool, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    // (effetto, immagine) dalle preferenze; `None` finché non sono lette.
    let mut cur = use_signal(|| None::<(String, String)>);
    let mut supported = use_signal(|| true);
    use_hook(move || {
        spawn(async move {
            if !crate::ui::settings::NATIVE_FX
                && let Ok(v) =
                    js("return !!(window.faxEffects && window.faxEffects.supported())").await
            {
                supported.set(v.as_bool().unwrap_or(false));
            }
            if let Ok(p) = js("return window.faxCall ? window.faxCall.prefs() : null").await {
                let effect = p["bgEffect"].as_str().unwrap_or("none").to_string();
                let image = p["bgImage"].as_str().unwrap_or_default().to_string();
                cur.set(Some((effect, image)));
            }
        });
    });

    let mut apply = move |effect: String, image: String| {
        cur.set(Some((effect.clone(), image.clone())));
        // `spawn_forever`: il salvataggio deve finire anche se il pannello si chiude.
        spawn_forever(async move {
            let patch = serde_json::json!({ "bgEffect": effect, "bgImage": image });
            if let Err(e) = backend::set_prefs(&patch.to_string()).await {
                store.set_error(format!("Effetto non applicato: {e}"));
            }
        });
    };

    let (effect, image) = cur().unwrap_or_else(|| ("none".into(), String::new()));
    let effect = if effect.is_empty() {
        "none".to_string()
    } else {
        effect
    };
    let options = [
        ("none", "video", "Nessuno"),
        ("blur", "sparkles", "Sfocato"),
        ("image", "image", "Immagine"),
    ];
    let img_for_pick = image.clone();

    rsx! {
        div { class: "soundboard call-fx", role: "dialog", aria_label: "Effetti della webcam",
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            div { class: "soundboard-head",
                strong { "Effetti della webcam" }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| on_close.call(()),
                    Icon { name: "x" }
                }
            }
            div { class: "soundboard-scroll",
                if !supported() {
                    p { class: "muted small", "Questo ambiente non permette di elaborare il video della webcam." }
                } else {
                    div { class: "theme-picker", role: "radiogroup",
                        for (value, icon, label) in options {
                            button { key: "{value}", r#type: "button", role: "radio",
                                class: if effect == value { "theme-option active" } else { "theme-option" },
                                "aria-checked": effect == value,
                                disabled: cur().is_none(),
                                onclick: {
                                    let img = img_for_pick.clone();
                                    move |_| apply(value.to_string(), img.clone())
                                },
                                span { class: "theme-label", Icon { name: icon } "{label}" }
                            }
                        }
                    }
                    if effect == "image" {
                        div { class: "fx-image-row",
                            if !image.is_empty() {
                                img { class: "fx-image-thumb", src: "{image}", alt: "Sfondo scelto" }
                            }
                            label { class: "btn sm",
                                Icon { name: "upload" }
                                if image.is_empty() { "Scegli un'immagine" } else { "Cambia immagine" }
                                input { r#type: "file", accept: "image/*", class: "sr-only",
                                    onchange: move |e: FormEvent| {
                                        let files = e.files();
                                        spawn(async move {
                                            let Some(f) = files.into_iter().next() else { return };
                                            match crate::ui::settings::background_image(f).await {
                                                Ok(small) => apply("image".into(), small),
                                                Err(e) => store.set_error(format!("Immagine non valida: {e}")),
                                            }
                                        });
                                    }
                                }
                            }
                        }
                        if image.is_empty() {
                            span { class: "hint", "Finché non scegli un'immagine la webcam resta senza effetti." }
                        }
                    }
                    if !cam {
                        span { class: "hint", "La camera è spenta: l'effetto si applica quando la accendi." }
                    } else if !crate::ui::settings::NATIVE_FX && effect != "none" {
                        span { class: "hint", "Il primo uso scarica il modello (circa 9 MB)." }
                    }
                }
            }
        }
    }
}

/// Media della chiamata nel motore nativo (desktop Linux): lì il volume per persona non
/// si regola, si può solo silenziare.
const NATIVE_MEDIA: bool = cfg!(all(feature = "desktop", target_os = "linux"));

/// Volume massimo di una persona, in percentuale: oltre il 100% `call.js` amplifica con
/// Web Audio (come `MAX_USER_VOLUME` lì).
const MAX_USER_VOLUME: u32 = 200;

/// Volume e silenziamento di una persona, solo per sé.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct UserAudio {
    volume: u32,
    muted: bool,
}

impl Default for UserAudio {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
        }
    }
}

fn set_user_audio(
    mut audio: Signal<std::collections::HashMap<String, UserAudio>>,
    user: String,
    ua: UserAudio,
) {
    let json = serde_json::to_string(&ua).unwrap_or_default();
    document::eval(&format!(
        "window.faxCall && window.faxCall.setUserAudio({}, {json})",
        serde_json::to_string(&user).unwrap_or_default()
    ));
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    crate::rtc::set_user_muted(&user, ua.muted);
    if ua == UserAudio::default() {
        audio.write().remove(&user);
    } else {
        audio.write().insert(user, ua);
    }
}

/// Tiene aggiornato `Store::has_camera`: controlla all'avvio, a ogni collegamento o
/// scollegamento di un dispositivo (evento `devicechange`) e comunque ogni 10 secondi
/// (il motore nativo del desktop Linux non ha eventi).
pub async fn watch_camera(mut store: Store) {
    loop {
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        let has = Some(crate::rtc::has_camera().await);
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        let has = backend::devices(false)
            .await
            .ok()
            .filter(|v| v["supported"].as_bool().unwrap_or(false))
            .and_then(|v| v["hasCamera"].as_bool());
        if let Some(has) = has
            && *store.has_camera.peek() != has
        {
            store.has_camera.set(has);
        }
        if cfg!(all(feature = "desktop", target_os = "linux")) {
            sleep_ms(10_000).await;
        } else {
            let _ = js(r#"const md = navigator.mediaDevices;
await new Promise((resolve) => {
  const done = () => { clearTimeout(t); if (md) md.removeEventListener("devicechange", done); resolve(); };
  const t = setTimeout(done, 10000);
  if (md) md.addEventListener("devicechange", done);
});
return null;"#)
            .await;
        }
    }
}

/// Clic destro su un riquadro video (disegnato da `call.js`): apre il menu dell'utente.
pub async fn listen_tile_menu(mut store: Store) {
    let mut ev = document::eval(
        r#"window.__faxTileMenu = (d) => dioxus.send(d);
await new Promise(() => {});"#,
    );
    while let Ok(v) = ev.recv::<serde_json::Value>().await {
        let Some(user) = v["user"].as_str().filter(|u| !u.is_empty()) else {
            continue;
        };
        store.user_menu.set(Some(crate::ui::user::UserMenuAt {
            user_id: user.to_string(),
            x: v["x"].as_f64().unwrap_or(0.0),
            y: v["y"].as_f64().unwrap_or(0.0),
        }));
    }
}

/// Volume, silenzia per me e «Silenzia per tutti» di un partecipante: la parte del menu
/// contestuale dell'utente (`ui::user::UserMenu`) che compare se è nella propria chiamata.
#[component]
pub fn CallUserControls(room_id: String, participant: Participant) -> Element {
    let store = use_context::<Store>();
    let p = participant;
    let mut audio = use_signal(std::collections::HashMap::<String, UserAudio>::new);
    use_hook(move || {
        spawn(async move {
            if let Ok(v) = js("return window.faxCall ? window.faxCall.userAudio() : {}").await
                && let Ok(map) = serde_json::from_value(v)
            {
                audio.set(map);
            }
        });
    });
    // Moderatori della stanza (livello ≥ 50): possono silenziare gli altri per tutti.
    let rid = room_id.clone();
    let can_moderate = use_resource(move || {
        let rid = rid.clone();
        async move {
            let me = store.client.peek().as_ref()?.user_id()?.to_string();
            let room = crate::matrix::room(&store.client(), &rid).ok()?;
            let members = crate::matrix::members(&room).await.ok()?;
            Some(members.iter().any(|m| m.user_id == me && m.power >= 50))
        }
    });
    let can_moderate = can_moderate.read().flatten().unwrap_or(false);
    let ua = audio.read().get(&p.user).cloned().unwrap_or_default();
    let user = p.user.clone();
    let user2 = p.user.clone();
    let (pid, name) = (p.id.clone(), p.name.clone());
    rsx! {
        div { class: "menu-sep" }
        div { class: "menu-label", Icon { name: "phone" } "In chiamata con te" }
        if !NATIVE_MEDIA {
            label { class: "menu-volume", title: "Volume di {p.name}, solo per te",
                Icon { name: pick(ua.muted || ua.volume == 0, "volume-x", "volume") }
                input { r#type: "range", min: 0, max: MAX_USER_VOLUME, step: 5, value: "{ua.volume}", disabled: ua.muted,
                    "aria-label": "Volume di {p.name}",
                    oninput: move |e: FormEvent| {
                        if let Ok(v) = e.value().parse::<u32>() {
                            let cur = audio.peek().get(&user).cloned().unwrap_or_default();
                            set_user_audio(audio, user.clone(), UserAudio { volume: v, ..cur });
                        }
                    } }
                span { class: if ua.volume > 100 { "small boost" } else { "muted small" }, "{ua.volume}%" }
            }
        }
        button { r#type: "button", class: if ua.muted { "menu-item active" } else { "menu-item" }, role: "menuitemcheckbox",
            "aria-checked": ua.muted,
            onclick: move |_| {
                let cur = audio.peek().get(&user2).cloned().unwrap_or_default();
                set_user_audio(audio, user2.clone(), UserAudio { muted: !cur.muted, ..cur });
            },
            Icon { name: pick(ua.muted, "volume", "volume-x") }
            if ua.muted { "Riattiva l'audio per me" } else { "Silenzia per me" }
        }
        if can_moderate && p.mic {
            button { r#type: "button", class: "menu-item danger", role: "menuitem",
                title: "Spegne il microfono di {p.name} per tutti (potrà riaccenderlo)",
                onclick: move |_| {
                    let (rid, id, name) = (room_id.clone(), pid.clone(), name.clone());
                    spawn(async move {
                        if store.report(store.api().mute_in_call(&rid, &id).await).is_some() {
                            notify(store, format!("Hai silenziato {name} per tutti"));
                        }
                    });
                },
                Icon { name: "mic-off" } "Silenzia per tutti"
            }
        }
    }
}

/// Partecipanti, con chi ha la mano alzata in cima (in ordine di richiesta), e in fondo
/// i membri della stanza non in chiamata, da invitare (squilla solo a loro).
#[component]
fn PeopleList(room_id: String, participants: Vec<Participant>) -> Element {
    let store = use_context::<Store>();
    let rid = room_id.clone();
    let members = use_resource(move || {
        let rid = rid.clone();
        async move {
            let room = crate::matrix::room(&store.client(), &rid).ok()?;
            crate::matrix::members(&room).await.ok()
        }
    });
    // Inviti appena inviati: il pulsante resta «Squilla…» finché dura l'avviso.
    let mut ringing = use_signal(std::collections::HashSet::<String>::new);
    let bot = store
        .api
        .read()
        .as_ref()
        .and_then(|a| a.service_user_id())
        .unwrap_or_default();
    let invitable: Vec<_> = members
        .read()
        .clone()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.user_id != bot && !participants.iter().any(|p| p.user == m.user_id))
        .collect();
    let invite_rid = room_id.clone();
    let invite = move |uid: String| {
        let rid = invite_rid.clone();
        ringing.write().insert(uid.clone());
        spawn(async move {
            let res = match crate::matrix::room(&store.client(), &rid) {
                Ok(room) => crate::matrix::send_call_invite(&room, &uid).await,
                Err(e) => Err(e),
            };
            if let Err(e) = res {
                store.set_error(format!("Invito non inviato: {e:#}"));
                ringing.write().remove(&uid);
                return;
            }
            sleep_ms(crate::matrix::RING_LIFETIME_MS as u32).await;
            ringing.write().remove(&uid);
        });
    };
    let mut raised: Vec<_> = participants
        .iter()
        .filter(|p| p.hand > 0.0)
        .cloned()
        .collect();
    raised.sort_by(|a, b| a.hand.total_cmp(&b.hand));
    let others: Vec<_> = participants
        .iter()
        .filter(|p| p.hand <= 0.0)
        .cloned()
        .collect();

    // Volume e silenziamento per persona, solo per sé (salvati da `call.js`).
    let mut audio = use_signal(std::collections::HashMap::<String, UserAudio>::new);
    use_hook(move || {
        spawn(async move {
            if let Ok(v) = js("return window.faxCall ? window.faxCall.userAudio() : {}").await
                && let Ok(map) = serde_json::from_value(v)
            {
                audio.set(map);
            }
        });
    });
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();
    // Moderatori della stanza (livello ≥ 50): possono silenziare gli altri per tutti.
    let can_moderate = members
        .read()
        .clone()
        .flatten()
        .unwrap_or_default()
        .iter()
        .any(|m| m.user_id == me && m.power >= 50);
    let mut open_audio = use_signal(|| None::<String>);
    let mute_rid = room_id.clone();
    // Invito per handle (anche di chi non è nella stanza) e link d'invito.
    let mut handle = use_signal(String::new);
    let mut show_link = use_signal(|| false);
    let can_link = crate::ui::use_rights(room_id.clone()).invite;
    let my_server = me
        .split_once(':')
        .map(|(_, s)| s.to_string())
        .unwrap_or_default();
    let handle_mxid = handle_to_mxid(&handle(), &my_server);

    let row = move |p: Participant, pos: Option<usize>| {
        let ua = audio.read().get(&p.user).cloned().unwrap_or_default();
        let expanded = open_audio.read().as_deref() == Some(p.id.as_str());
        let mute_rid = mute_rid.clone();
        rsx! {
            li { key: "{p.id}", class: if p.speaking && p.mic { "person speaking" } else { "person" },
                oncontextmenu: {
                    let user = p.user.clone();
                    move |e: MouseEvent| crate::ui::user::open_menu(store, &user, &e)
                },
                Avatar { seed: p.user.clone(), label: p.user.clone(), size: "sm" }
                div { class: "person-name",
                    strong { "{p.name}" if p.local { span { class: "muted", " (tu)" } } }
                    if let Some(i) = pos { span { class: "muted small", "Mano alzata · {i}º in coda" } }
                    else if ua.muted { span { class: "muted small", "Silenziato per te" } }
                    else if ua.volume != 100 { span { class: "muted small", "Volume {ua.volume}%" } }
                }
                div { class: "person-icons",
                    if !p.local {
                        button { r#type: "button", class: if ua.muted { "icon-btn ghost sm off" } else { "icon-btn ghost sm" },
                            title: "Volume di {p.name} (solo per te)", aria_expanded: "{expanded}",
                            onclick: {
                                let id = p.id.clone();
                                move |_| open_audio.set(if expanded { None } else { Some(id.clone()) })
                            },
                            Icon { name: "volume" }
                        }
                    }
                    if p.screen { span { title: "Condivide lo schermo", Icon { name: "screen" } } }
                    if p.cam { span { title: "Camera accesa", Icon { name: "video" } } }
                    if !p.mic { span { class: "off", title: "Microfono spento", Icon { name: "mic-off" } } }
                    if pos.is_some() {
                        if p.local {
                            button { r#type: "button", class: "btn sm", onclick: move |_| { spawn(toggle(store, "toggleHand")); },
                                "Abbassa"
                            }
                        } else {
                            span { class: "hand", title: "Mano alzata", CallIcon { name: "hand" } }
                        }
                    }
                }
                if expanded && !p.local {
                    div { class: "person-audio",
                        if !NATIVE_MEDIA {
                            label { class: "person-volume",
                                span { class: "muted small", "Volume (solo per te)" }
                                input { r#type: "range", min: 0, max: MAX_USER_VOLUME, step: 5, value: "{ua.volume}", disabled: ua.muted,
                                    oninput: {
                                        let user = p.user.clone();
                                        move |e: FormEvent| {
                                            if let Ok(v) = e.value().parse::<u32>() {
                                                let cur = audio.peek().get(&user).cloned().unwrap_or_default();
                                                set_user_audio(audio, user.clone(), UserAudio { volume: v, ..cur });
                                            }
                                        }
                                    } }
                                span { class: if ua.volume > 100 { "small boost" } else { "muted small" }, "{ua.volume}%" }
                            }
                        }
                        label { class: "switch-inline",
                            input { r#type: "checkbox", checked: ua.muted,
                                onchange: {
                                    let user = p.user.clone();
                                    move |e: FormEvent| {
                                        let cur = audio.peek().get(&user).cloned().unwrap_or_default();
                                        set_user_audio(audio, user.clone(), UserAudio { muted: e.checked(), ..cur });
                                    }
                                } }
                            span { "Silenzia per me" }
                        }
                        if can_moderate && p.mic {
                            button { r#type: "button", class: "btn sm danger-outline",
                                title: "Spegne il microfono di {p.name} per tutti (potrà riaccenderlo)",
                                onclick: {
                                    let (rid, id, name) = (mute_rid.clone(), p.id.clone(), p.name.clone());
                                    move |_| {
                                        let (rid, id, name) = (rid.clone(), id.clone(), name.clone());
                                        spawn(async move {
                                            if store.report(store.api().mute_in_call(&rid, &id).await).is_some() {
                                                notify(store, format!("Hai silenziato {name} per tutti"));
                                            }
                                        });
                                    }
                                },
                                Icon { name: "mic-off" } "Silenzia per tutti"
                            }
                        }
                    }
                }
            }
        }
    };

    rsx! {
        div { class: "people",
            if !raised.is_empty() {
                div { class: "people-label", CallIcon { name: "hand" } "Mani alzate · {raised.len()}" }
                ul { class: "people-list",
                    for (i, p) in raised.into_iter().enumerate() { {row(p, Some(i + 1))} }
                }
            }
            if !others.is_empty() || participants.is_empty() {
                div { class: "people-label", "In chiamata · {others.len()}" }
                ul { class: "people-list",
                    for p in others { {row(p, None)} }
                }
            }
            div { class: "people-label plain", Icon { name: "user-plus" } "Aggiungi persone" }
            form { class: "people-invite",
                onsubmit: move |e: FormEvent| {
                    e.prevent_default();
                    let uid = handle_to_mxid(&handle.peek(), &my_server);
                    if let Some(uid) = uid {
                        add_to_call(store, uid);
                        handle.set(String::new());
                    }
                },
                input { class: "input", value: "{handle}", placeholder: "@utente:server o utente",
                    "aria-label": "Handle della persona da aggiungere alla chiamata",
                    autocomplete: "off", spellcheck: "false",
                    oninput: move |e| handle.set(e.value()) }
                button { r#type: "submit", class: "btn sm primary", disabled: handle_mxid.is_none(),
                    title: "Invita nella stanza (se serve) e fai squillare",
                    Icon { name: "phone" } "Invita"
                }
            }
            if show_link() {
                InviteLinkCard { room_id: room_id.clone() }
            } else if can_link {
                button { r#type: "button", class: "btn sm ghost people-link-btn",
                    onclick: move |_| show_link.set(true),
                    Icon { name: "link" } "Invita con un link"
                }
            }
            if !invitable.is_empty() {
                div { class: "people-label", "Invita nella chiamata · {invitable.len()}" }
                ul { class: "people-list invitable",
                    for m in invitable {
                        li { key: "{m.user_id}", class: "person",
                            Avatar { seed: m.user_id.clone(), label: m.name.clone(), size: "sm" }
                            div { class: "person-name",
                                strong { "{m.name}" }
                                span { class: "muted small", "{m.user_id}" }
                            }
                            if ringing.read().contains(&m.user_id) {
                                span { class: "btn sm ghost ringing", title: "Invito inviato",
                                    Icon { name: "phone-call" } "Squilla…"
                                }
                            } else {
                                button { r#type: "button", class: "btn sm", title: "Fai squillare {m.name}",
                                    onclick: {
                                        let uid = m.user_id.clone();
                                        let mut invite = invite.clone();
                                        move |_| invite(uid.clone())
                                    },
                                    Icon { name: "phone" } "Invita"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---------- pannello della chiamata attiva (barra laterale) ----------

/// Pannello in stile Discord, visibile ovunque durante una chiamata:
/// stato, stanza, durata e controlli rapidi.
#[component]
pub fn CallDock() -> Element {
    let store = use_context::<Store>();
    let call = store.call.read().clone();
    let Some(rid) = call.room_id.clone() else {
        return rsx! {};
    };
    let name = room_name(&store, &rid);
    let m = &call.media;
    let keys = SHORTCUTS.read().clone();
    let (cls, label) = if call.connecting {
        ("connecting", "Connessione…")
    } else if m.status == "reconnecting" {
        ("reconnecting", "Riconnessione…")
    } else {
        ("connected", "In chiamata")
    };
    let ready = !call.connecting;
    rsx! {
        div { class: "call-dock",
            button { r#type: "button", class: "dock-info", title: "Torna alla chiamata",
                onclick: move |_| focus_call(store),
                span { class: "dock-status",
                    span { class: "call-status {cls}", span { class: "status-dot" } "{label}" }
                    if ready { SignalBars { quality: m.quality.clone(), rtt: m.rtt, show_ping: true } }
                }
                span { class: "dock-room",
                    "{name}"
                    if ready { " · " CallTimer { since: call.started_ms } }
                }
            }
            div { class: "dock-actions",
                button { r#type: "button", class: if m.mic { "icon-btn ghost sm" } else { "icon-btn ghost sm off" },
                    title: hint(if m.mic { "Silenzia" } else { "Attiva microfono" }, &keys, Action::Mic), disabled: !ready,
                    onclick: move |_| { spawn(toggle(store, "toggleMic")); },
                    Icon { name: pick(m.mic, "mic", "mic-off") }
                }
                button { r#type: "button", class: if m.deaf { "icon-btn ghost sm off" } else { "icon-btn ghost sm" },
                    title: hint(if m.deaf { "Riattiva l'audio della chiamata" } else { "Disattiva l'audio della chiamata" }, &keys, Action::Audio), disabled: !ready,
                    onclick: move |_| { spawn(toggle(store, "toggleAudio")); },
                    Icon { name: pick(m.deaf, "headphones-off", "headphones") }
                }
                if *store.has_camera.read() || m.cam {
                    button { r#type: "button", class: if m.cam { "icon-btn ghost sm" } else { "icon-btn ghost sm off" },
                        title: hint(if m.cam { "Spegni camera" } else { "Accendi camera" }, &keys, Action::Cam), disabled: !ready,
                        onclick: move |_| { spawn(toggle(store, "toggleCam")); },
                        Icon { name: pick(m.cam, "video", "video-off") }
                    }
                }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Torna alla chiamata",
                    onclick: move |_| focus_call(store),
                    CallIcon { name: "arrow-up-right" }
                }
                button { r#type: "button", class: "icon-btn ghost sm danger", title: hint("Esci dalla chiamata", &keys, Action::Leave),
                    onclick: move |_| { spawn(leave_call(store)); },
                    CallIcon { name: "phone-off" }
                }
            }
        }
    }
}

/// Banner globale di una chiamata in arrivo: si risponde da qualunque vista, senza aprire
/// la stanza o la chat di chi chiama.
#[component]
pub fn IncomingCallBanner() -> Element {
    let store = use_context::<Store>();
    let mut busy = use_signal(|| false);
    let Some(inc) = store.incoming.read().clone() else {
        return rsx! {};
    };
    let rid = inc.notify.room_id.clone();
    let caller = inc.caller.clone();
    let switching = store.call.read().room_id.is_some();
    let answer = move |_| {
        let rid = rid.clone();
        spawn_forever(async move {
            busy.set(true);
            match join_with_prefs(store, rid.clone()).await {
                Ok(()) => focus_room_call(store, rid),
                Err(e) => store.set_error(format!("Impossibile entrare nella chiamata: {e:#}")),
            }
            crate::notify::dismiss(store);
            busy.set(false);
        });
    };
    rsx! {
        div { class: "incoming-call", role: "alertdialog", aria_label: "Chiamata in arrivo",
            div { class: "incoming-avatar ringing",
                Avatar { seed: inc.notify.sender.clone(), label: caller.clone(), size: "md" }
            }
            div { class: "incoming-text",
                strong { "{caller}" }
                span { class: "muted",
                    if inc.dm { "ti sta chiamando" }
                    else if inc.invited { "ti invita nella chiamata in «{inc.room_name}»" }
                    else { "ha avviato una chiamata in «{inc.room_name}»" }
                }
                if switching { span { class: "muted small", "Rispondendo lascerai la chiamata in corso." } }
            }
            div { class: "incoming-actions",
                button { r#type: "button", class: "icon-btn round danger", title: "Rifiuta",
                    aria_label: "Rifiuta", onclick: move |_| crate::notify::dismiss(store),
                    CallIcon { name: "phone-off" }
                }
                button { r#type: "button", class: "icon-btn round accept", title: "Partecipa",
                    aria_label: "Partecipa", disabled: busy(), onclick: answer,
                    if busy() { Icon { name: "loader", class: "spin" } } else { Icon { name: "phone" } }
                }
            }
        }
    }
}

/// Avvisi della chiamata («Anna è entrata», «mano alzata»…) quando la vista della
/// chiamata non è aperta: si vedono da qualunque schermata, e un clic riporta lì.
#[component]
pub fn CallNoticeToast() -> Element {
    let store = use_context::<Store>();
    let call = store.call.read();
    if (store.call_view)() || call.room_id.is_none() {
        return rsx! {};
    }
    let Some((id, text)) = call.notice.clone() else {
        return rsx! {};
    };
    rsx! {
        button { key: "{id}", r#type: "button", class: "call-notice global", role: "status",
            title: "Torna alla chiamata",
            onclick: move |_| focus_call(store),
            Icon { name: "phone" }
            span { "{text}" }
        }
    }
}

/// Indicatore compatto per la barra mobile: tocca per tornare alla chiamata.
#[component]
pub fn CallPill() -> Element {
    let store = use_context::<Store>();
    let call = store.call.read();
    if call.room_id.is_none() {
        return rsx! {};
    }
    let muted = !call.media.mic && !call.connecting;
    rsx! {
        button { r#type: "button", class: "call-pill", title: "Torna alla chiamata",
            onclick: move |_| focus_call(store),
            span { class: "status-dot" }
            Icon { name: pick(muted, "mic-off", "phone") }
            span { "In chiamata" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messaggio_js() {
        assert_eq!(
            js_message(
                "Failed to eval: Error: could not establish pc connection\n    at foo (x.js:1)"
            ),
            "could not establish pc connection"
        );
        assert_eq!(js_message("boom"), "boom");
    }

    #[test]
    fn suoni_delle_azioni() {
        let person = |user: &str, screen: bool| Participant {
            id: format!("{user}|1"),
            user: user.into(),
            screen,
            ..Default::default()
        };
        let base = MediaState {
            status: "connected".into(),
            participants: vec![person("@a:x", false)],
            ..Default::default()
        };
        let with = |f: fn(&mut MediaState)| {
            let mut st = base.clone();
            f(&mut st);
            st
        };
        assert!(cues(&base, &base).is_empty());
        assert_eq!(cues(&base, &with(|s| s.mic = true)), ["mic-on"]);
        assert_eq!(cues(&with(|s| s.mic = true), &base), ["mic-off"]);
        let deaf = with(|s| s.deaf = true);
        assert_eq!(cues(&base, &deaf), ["audio-off"]);
        assert_eq!(cues(&deaf, &base), ["audio-on"]);
        assert_eq!(cues(&base, &with(|s| s.hand = true)), ["hand"]);
        assert!(cues(&with(|s| s.hand = true), &base).is_empty());

        let alone = with(|s| s.participants.clear());
        assert_eq!(cues(&alone, &base), ["peer-join"]);
        assert_eq!(cues(&base, &alone), ["peer-leave"]);
        let sharing = MediaState {
            participants: vec![person("@a:x", true)],
            ..base.clone()
        };
        assert_eq!(cues(&base, &sharing), ["screen-on"]);
        assert_eq!(cues(&alone, &sharing), ["peer-join"], "uno solo");
        // Audio spento: degli altri non si sente niente.
        let quiet = MediaState {
            deaf: true,
            ..alone.clone()
        };
        assert!(cues(&quiet, &deaf).is_empty());
        // Una riconnessione svuota la lista per un momento.
        let lost = MediaState {
            status: "reconnecting".into(),
            ..alone.clone()
        };
        assert!(cues(&base, &lost).is_empty() && cues(&lost, &base).is_empty());
    }

    #[test]
    fn handle_invito() {
        let s = "fax.example";
        assert_eq!(
            handle_to_mxid("mario", s).as_deref(),
            Some("@mario:fax.example")
        );
        assert_eq!(
            handle_to_mxid(" @mario ", s).as_deref(),
            Some("@mario:fax.example")
        );
        assert_eq!(
            handle_to_mxid("@mario:altro.org", s).as_deref(),
            Some("@mario:altro.org")
        );
        assert_eq!(
            handle_to_mxid("mario:altro.org", s).as_deref(),
            Some("@mario:altro.org")
        );
        assert_eq!(handle_to_mxid("  @ ", s), None);
        assert_eq!(handle_to_mxid("ma rio", s), None);
    }

    #[test]
    fn durata() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(65_000), "01:05");
        assert_eq!(format_duration(3_725_000), "1:02:05");
    }

    #[test]
    fn stato_js() {
        let v = serde_json::json!({
            "status": "connected", "mic": true,
            "participants": [{ "id": "@a:x|1", "user": "@a:x", "name": "a", "hand": 17.0 }]
        });
        let s: MediaState = serde_json::from_value(v).unwrap();
        assert!(s.mic && !s.cam);
        assert_eq!(s.participants[0].hand, 17.0);
    }
}
