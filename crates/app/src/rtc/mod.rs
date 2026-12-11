//! Chiamate native per il desktop Linux.
//!
//! La WebKitGTK delle distro è compilata senza WebRTC, quindi `livekit-client`
//! nella webview non può funzionare. Qui il media passa dal SDK Rust di LiveKit:
//!
//! - microfono e casse: `PlatformAudio` (PulseAudio/ALSA, con cancellazione dell'eco);
//! - camera: V4L2 ([`camera`]), con sfondo sfocato o sostituito ([`effects`]);
//! - condivisione schermo: portale xdg + PipeWire ([`screen`]);
//! - video verso la webview: flussi MJPEG da `127.0.0.1` ([`video`]).
//!
//! Il motore gira in un thread con un suo runtime tokio e riceve comandi da un
//! canale; lo stato esce come [`MediaState`], lo stesso che `call.js` produce sul
//! web, così la UI della chiamata è la stessa.

mod camera;
mod effects;
mod screen;
mod video;

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use futures::StreamExt;
use livekit::{
    AudioProcessingOptions, PlatformAudio,
    options::{DegradationPreference, TrackPublishOptions, VideoCodec, VideoEncoding, screenshare},
    prelude::*,
    track::VideoQuality,
    webrtc::{
        audio_stream::native::NativeAudioStream,
        video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
        video_stream::native::NativeVideoStream,
    },
};
use serde::Deserialize;
use tokio::sync::{mpsc, oneshot, watch};

use crate::ui::call::{MediaState, Participant};

/// Preferenze delle chiamate, come le salva `call.js` (localStorage).
#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    pub audio_input: String,
    pub video_input: String,
    pub audio_output: String,
    pub echo_cancellation: bool,
    pub noise_suppression: bool,
    pub auto_gain_control: bool,
    /// Condivisione schermo: `motion` (fluida, 30 fps) o `detail` (testo nitido, 15 fps).
    pub screen_mode: String,
    /// Effetto della webcam: `none`, `blur` o `image`.
    pub bg_effect: String,
    /// Immagine di sfondo (data URL JPEG già ridotto da `faxEffects.shrinkImage`).
    pub bg_image: String,
}

impl Prefs {
    /// Fotogrammi al secondo della condivisione schermo.
    fn screen_fps(&self) -> u64 {
        if self.screen_mode == "detail" { 15 } else { 30 }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            audio_input: String::new(),
            video_input: String::new(),
            audio_output: String::new(),
            echo_cancellation: true,
            noise_suppression: true,
            auto_gain_control: true,
            screen_mode: "motion".into(),
            bg_effect: String::new(),
            bg_image: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Toggle {
    Mic,
    Cam,
    Screen,
    Hand,
}

enum Cmd {
    Join {
        url: String,
        token: String,
        mic: bool,
        cam: bool,
        prefs: Prefs,
        reply: oneshot::Sender<Result<Option<String>, String>>,
    },
    Leave(oneshot::Sender<()>),
    Toggle(Toggle, oneshot::Sender<Result<bool, String>>),
    Prefs(Prefs),
    Devices(oneshot::Sender<serde_json::Value>),
    /// La condivisione schermo `id` è finita da sola.
    ScreenEnded(u64),
    /// Rilevamento locale della voce di un partecipante remoto (identità, parla).
    Speaking(String, bool),
    /// Riapplica il silenziamento locale degli utenti ([`set_user_muted`]).
    UserAudio,
    /// Messaggio dati per tutti i partecipanti (argomento, contenuto).
    SendData(String, Vec<u8>),
    /// Anteprima della camera fuori chiamata (`Some(dispositivo)`) o spegnimento.
    Preview(
        Option<String>,
        oneshot::Sender<Result<Option<String>, String>>,
    ),
}

struct Engine {
    tx: mpsc::UnboundedSender<Cmd>,
    state: watch::Receiver<MediaState>,
    /// Incrementato da [`leave`] fuori dalla coda dei comandi, così una
    /// connessione ancora in corso (es. porte chiuse dal firewall) si interrompe
    /// subito invece di bloccare l'uscita fino al timeout.
    cancel: watch::Sender<u64>,
}

/// Messaggio per una connessione che non arriva mai: di solito una rete che
/// blocca le porte di LiveKit (7881/tcp, UDP del media).
pub const TIMEOUT_MSG: &str = "il server delle chiamate non risponde. La rete potrebbe bloccare \
     le porte delle chiamate (es. rete aziendale): prova con un'altra connessione.";

/// Oltre questo tempo una connessione a LiveKit si considera fallita.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

fn engine() -> &'static Engine {
    static E: OnceLock<Engine> = OnceLock::new();
    E.get_or_init(|| {
        let (tx, rx) = mpsc::unbounded_channel();
        let (state_tx, state) = watch::channel(MediaState {
            status: "idle".into(),
            ..Default::default()
        });
        let me = tx.clone();
        let (cancel, cancel_rx) = watch::channel(0u64);
        std::thread::Builder::new()
            .name("fax-call".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("fax-call-rt")
                    .enable_all()
                    .build()
                    .expect("runtime delle chiamate");
                rt.block_on(
                    Actor {
                        me,
                        state: state_tx,
                        cancel: cancel_rx,
                        call: None,
                        preview: None,
                    }
                    .run(rx),
                );
            })
            .expect("thread delle chiamate");
        Engine { tx, state, cancel }
    })
}

async fn ask<T>(make: impl FnOnce(oneshot::Sender<T>) -> Cmd) -> Option<T> {
    let (tx, rx) = oneshot::channel();
    engine().tx.send(make(tx)).ok()?;
    rx.await.ok()
}

// ---------- API usata dalla UI (funziona da qualsiasi executor) ----------

/// Entra nella chiamata. `Ok(Some(avviso))` se si è connessi ma un dispositivo
/// non è partito.
pub async fn join(
    url: String,
    token: String,
    mic: bool,
    cam: bool,
    prefs: Prefs,
) -> Result<Option<String>, String> {
    effects::set(&prefs.bg_effect, &prefs.bg_image);
    ask(|reply| Cmd::Join {
        url,
        token,
        mic,
        cam,
        prefs,
        reply,
    })
    .await
    .unwrap_or_else(|| Err("motore delle chiamate non disponibile".into()))
}

pub async fn leave() {
    engine().cancel.send_modify(|g| *g += 1);
    ask(Cmd::Leave).await;
}

pub async fn toggle(what: Toggle) -> Result<bool, String> {
    ask(|r| Cmd::Toggle(what, r))
        .await
        .unwrap_or_else(|| Err("non sei in chiamata".into()))
}

/// Utenti (MXID) silenziati solo per sé: il loro audio non si riproduce.
fn muted_users() -> &'static std::sync::Mutex<HashSet<String>> {
    static M: OnceLock<std::sync::Mutex<HashSet<String>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// Silenzia (o riattiva) l'audio di un utente solo per sé. Sul nativo il volume non è
/// regolabile per traccia: si può solo spegnerla.
pub fn set_user_muted(user: &str, muted: bool) {
    if let Ok(mut m) = muted_users().lock() {
        if muted {
            m.insert(user.to_string());
        } else {
            m.remove(user);
        }
    }
    let _ = engine().tx.send(Cmd::UserAudio);
}

/// Argomento dei messaggi della soundboard.
pub const SOUNDBOARD_TOPIC: &str = "soundboard";

fn sounds_tx() -> &'static tokio::sync::broadcast::Sender<String> {
    static S: OnceLock<tokio::sync::broadcast::Sender<String>> = OnceLock::new();
    S.get_or_init(|| tokio::sync::broadcast::channel(16).0)
}

/// Suoni della soundboard arrivati dagli altri partecipanti (JSON, vedi `call.js`).
pub fn sounds() -> tokio::sync::broadcast::Receiver<String> {
    sounds_tx().subscribe()
}

/// Manda un suono della soundboard agli altri partecipanti.
pub fn send_sound(json: String) {
    let _ = engine()
        .tx
        .send(Cmd::SendData(SOUNDBOARD_TOPIC.into(), json.into_bytes()));
}

pub fn set_prefs(p: Prefs) {
    effects::set(&p.bg_effect, &p.bg_image);
    let _ = engine().tx.send(Cmd::Prefs(p));
}

/// Effetto della webcam da applicare subito (anteprima delle impostazioni).
pub fn set_effect(effect: &str, image: &str) {
    effects::set(effect, image);
}

/// Accende l'anteprima della camera `device` (vuoto = la prima) e restituisce
/// l'URL del flusso MJPEG; con `None` la spegne. In chiamata con la camera accesa
/// si riusa il flusso della chiamata.
pub async fn preview(device: Option<String>) -> Result<Option<String>, String> {
    ask(|r| Cmd::Preview(device, r))
        .await
        .unwrap_or_else(|| Err("motore delle chiamate non disponibile".into()))
}

/// Spegne l'anteprima senza aspettare (per l'uscita dalla pagina).
pub fn preview_off() {
    let (tx, _) = oneshot::channel();
    let _ = engine().tx.send(Cmd::Preview(None, tx));
}

/// Dispositivi nella stessa forma di `faxCall.devices()`.
pub async fn devices() -> serde_json::Value {
    ask(Cmd::Devices)
        .await
        .unwrap_or_else(|| serde_json::json!({ "supported": false }))
}

pub fn subscribe() -> watch::Receiver<MediaState> {
    engine().state.clone()
}

// ---------- motore ----------

struct LocalVideo {
    sid: TrackSid,
    slot: u64,
    /// Tiene viva la cattura (camera o schermo): il drop la ferma.
    _capture: Box<dyn Send>,
    screen_id: u64,
}

struct RemoteVideo {
    identity: String,
    screen: bool,
    slot: u64,
    task: tokio::task::JoinHandle<()>,
}

struct Call {
    room: Room,
    events: mpsc::UnboundedReceiver<RoomEvent>,
    audio: Option<PlatformAudio>,
    mic: Option<(LocalAudioTrack, TrackSid)>,
    cam: Option<LocalVideo>,
    screen: Option<LocalVideo>,
    remote: HashMap<TrackSid, RemoteVideo>,
    /// Chi parla secondo il server (in ritardo di qualche centinaio di ms).
    speaking: HashSet<String>,
    /// Misura locale del volume dei microfoni remoti: (identità, task).
    meters: HashMap<TrackSid, (String, tokio::task::JoinHandle<()>)>,
    /// Chi parla secondo la misura locale (risponde subito, come Discord).
    heard: HashSet<String>,
    /// Tracce audio remote (identità, traccia), per silenziarle solo per sé.
    audio_tracks: HashMap<TrackSid, (String, RemoteAudioTrack)>,
    /// Qualità della propria connessione secondo il server.
    quality: Option<ConnectionQuality>,
    prefs: Prefs,
    status: &'static str,
}

struct Actor {
    me: mpsc::UnboundedSender<Cmd>,
    state: watch::Sender<MediaState>,
    cancel: watch::Receiver<u64>,
    call: Option<Call>,
    /// Anteprima della camera fuori chiamata: (cattura, slot del flusso, dispositivo).
    preview: Option<(camera::Camera, u64, String)>,
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let ev = async {
                match self.call.as_mut() {
                    Some(c) => c.events.recv().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(cmd) => self.command(cmd).await,
                    None => break,
                },
                ev = ev => match ev {
                    Some(ev) => self.event(ev).await,
                    None => self.end().await,
                },
            }
        }
    }

    fn emit(&self) {
        let st = match &self.call {
            Some(c) => c.snapshot(),
            None => MediaState {
                status: "idle".into(),
                ..Default::default()
            },
        };
        self.state.send_replace(st);
    }

    async fn end(&mut self) {
        if let Some(c) = self.call.take() {
            c.close().await;
        }
        self.emit();
    }

    async fn command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join {
                url,
                token,
                mic,
                cam,
                prefs,
                reply,
            } => {
                self.end().await;
                // La camera non si può aprire due volte.
                self.stop_preview();
                let r = self.join(url, token, mic, cam, prefs).await;
                self.emit();
                let _ = reply.send(r);
            }
            Cmd::Leave(reply) => {
                self.end().await;
                let _ = reply.send(());
            }
            Cmd::Toggle(what, reply) => {
                if what == Toggle::Cam {
                    self.stop_preview();
                }
                let me = self.me.clone();
                let r = match self.call.as_mut() {
                    Some(c) => c.toggle(what, me).await,
                    None => Err("non sei in chiamata".into()),
                };
                self.emit();
                let _ = reply.send(r);
            }
            Cmd::Prefs(p) => {
                if let Some(c) = self.call.as_mut() {
                    c.apply_prefs(p);
                }
            }
            Cmd::UserAudio => {
                if let Some(c) = self.call.as_ref() {
                    c.apply_user_audio();
                }
            }
            Cmd::SendData(topic, payload) => {
                if let Some(c) = self.call.as_ref() {
                    let packet = livekit::DataPacket {
                        payload,
                        topic: Some(topic),
                        reliable: true,
                        ..Default::default()
                    };
                    if let Err(e) = c.room.local_participant().publish_data(packet).await {
                        tracing::warn!("dati non inviati: {e}");
                    }
                }
            }
            Cmd::Devices(reply) => {
                let audio = self.call.as_ref().and_then(|c| c.audio.clone());
                let _ = reply.send(list_devices(audio).await);
            }
            Cmd::Speaking(id, on) => {
                if let Some(c) = self.call.as_mut() {
                    let changed = if on {
                        c.heard.insert(id)
                    } else {
                        c.heard.remove(&id)
                    };
                    if changed {
                        self.emit();
                    }
                }
            }
            Cmd::Preview(device, reply) => {
                let r = match device {
                    Some(d) => self.start_preview(d).await.map(Some),
                    None => {
                        self.stop_preview();
                        Ok(None)
                    }
                };
                let _ = reply.send(r);
            }
            Cmd::ScreenEnded(id) => {
                if let Some(c) = self.call.as_mut()
                    && c.screen.as_ref().is_some_and(|s| s.screen_id == id)
                {
                    c.stop_screen().await;
                    self.emit();
                }
            }
        }
    }

    async fn start_preview(&mut self, device: String) -> Result<String, String> {
        if let Some(cam) = self.call.as_ref().and_then(|c| c.cam.as_ref()) {
            return Ok(video::hub().url(cam.slot));
        }
        if let Some((_, slot, d)) = &self.preview
            && *d == device
        {
            return Ok(video::hub().url(*slot));
        }
        self.stop_preview();
        let id = device.clone();
        let (dev, w, h, fourcc) = tokio::task::spawn_blocking(move || camera::Camera::open(&id))
            .await
            .map_err(|e| e.to_string())??;
        let (slot, sink) = video::hub().create();
        let cam = camera::Camera::start(dev, (w, h, fourcc), None, sink);
        self.preview = Some((cam, slot, device));
        Ok(video::hub().url(slot))
    }

    fn stop_preview(&mut self) {
        if let Some((cam, slot, _)) = self.preview.take() {
            cam.stop_wait(std::time::Duration::from_millis(300));
            video::hub().remove(slot);
        }
    }

    async fn join(
        &mut self,
        url: String,
        token: String,
        mic: bool,
        cam: bool,
        prefs: Prefs,
    ) -> Result<Option<String>, String> {
        // Prima l'audio, così la riproduzione è pronta quando arrivano le tracce.
        let audio = PlatformAudio::new()
            .map_err(|e| tracing::warn!("audio: {e}"))
            .ok();
        let mut opts = RoomOptions::default();
        // Niente adaptive stream: l'SDK Rust non conosce la misura dei riquadri e il
        // server resterebbe sullo strato più basso (180p). La qualità di ogni traccia
        // la sceglie `pump_remote` in base alla misura riportata da `call.js`.
        opts.adaptive_stream = false;
        opts.dynacast = true;
        let mut cancel = self.cancel.clone();
        cancel.mark_unchanged();
        let (room, events) = tokio::select! {
            r = tokio::time::timeout(CONNECT_TIMEOUT, Room::connect(&url, &token, opts)) => match r {
                Ok(r) => r.map_err(|e| e.to_string())?,
                Err(_) => return Err(TIMEOUT_MSG.into()),
            },
            _ = cancel.changed() => return Err("connessione annullata".into()),
        };
        let mut call = Call {
            room,
            events,
            audio,
            mic: None,
            cam: None,
            screen: None,
            remote: HashMap::new(),
            speaking: HashSet::new(),
            meters: HashMap::new(),
            heard: HashSet::new(),
            audio_tracks: HashMap::new(),
            quality: None,
            prefs: Prefs::default(),
            status: "connected",
        };
        call.apply_prefs(prefs);
        // Tracce già presenti al momento dell'ingresso.
        for p in call.room.remote_participants().values() {
            for publication in p.track_publications().values() {
                match publication.track() {
                    Some(RemoteTrack::Video(t)) => {
                        call.add_remote_video(p.identity().to_string(), publication, t);
                    }
                    Some(RemoteTrack::Audio(t)) => {
                        call.add_meter(
                            p.identity().to_string(),
                            publication.sid(),
                            t,
                            self.me.clone(),
                        );
                    }
                    None => {}
                }
            }
        }
        let mut warning = None;
        if mic && let Err(e) = call.publish_mic().await {
            warning = Some(format!("Microfono non disponibile: {e}"));
        }
        if cam && let Err(e) = call.start_cam().await {
            warning = Some(format!("Camera non disponibile: {e}"));
        }
        self.call = Some(call);
        Ok(warning)
    }

    async fn event(&mut self, ev: RoomEvent) {
        let Some(c) = self.call.as_mut() else { return };
        match ev {
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Video(t),
                publication,
                participant,
            } => {
                c.add_remote_video(participant.identity().to_string(), &publication, t);
            }
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(t),
                publication,
                participant,
            } => {
                c.add_meter(
                    participant.identity().to_string(),
                    publication.sid(),
                    t,
                    self.me.clone(),
                );
            }
            RoomEvent::TrackUnsubscribed { publication, .. } => {
                c.remove_remote_video(&publication.sid());
                c.remove_meter(&publication.sid());
            }
            RoomEvent::ParticipantDisconnected(p) => {
                let id = p.identity().to_string();
                let gone: Vec<_> = c
                    .remote
                    .iter()
                    .filter(|(_, v)| v.identity == id)
                    .map(|(k, _)| k.clone())
                    .collect();
                for sid in gone {
                    c.remove_remote_video(&sid);
                }
                let gone: Vec<_> = c
                    .meters
                    .iter()
                    .filter(|(_, (who, _))| *who == id)
                    .map(|(k, _)| k.clone())
                    .collect();
                for sid in gone {
                    c.remove_meter(&sid);
                }
                c.speaking.remove(&id);
                c.heard.remove(&id);
            }
            RoomEvent::ActiveSpeakersChanged { speakers } => {
                c.speaking = speakers.iter().map(|p| p.identity().to_string()).collect();
            }
            RoomEvent::Reconnecting => c.status = "reconnecting",
            RoomEvent::Reconnected => c.status = "connected",
            RoomEvent::Disconnected { .. } => {
                self.end().await;
                return;
            }
            RoomEvent::ConnectionQualityChanged {
                quality,
                participant,
            } => {
                if participant.identity() != c.room.local_participant().identity()
                    || c.quality == Some(quality)
                {
                    return;
                }
                c.quality = Some(quality);
            }
            RoomEvent::DataReceived { payload, topic, .. } => {
                if topic.as_deref() == Some(SOUNDBOARD_TOPIC)
                    && let Ok(json) = String::from_utf8(payload.to_vec())
                {
                    let _ = sounds_tx().send(json);
                }
                return;
            }
            RoomEvent::ChatMessage { .. } => return,
            _ => {}
        }
        self.emit();
    }
}

/// Spegne la riproduzione della traccia se il suo utente è silenziato per sé.
fn apply_user_mute(identity: &str, track: &RemoteAudioTrack) {
    let user = identity.split('|').next().unwrap_or(identity);
    let muted = muted_users().lock().is_ok_and(|m| m.contains(user));
    track.rtc_track().set_enabled(!muted);
}

fn mxid(name: &str, identity: &str) -> String {
    let n = if name.is_empty() { identity } else { name };
    n.split('|').next().unwrap_or(n).to_string()
}

fn short(mxid: &str) -> String {
    mxid.trim_start_matches('@')
        .split(':')
        .next()
        .unwrap_or(mxid)
        .to_string()
}

fn hand_of(attrs: &HashMap<String, String>) -> f64 {
    match attrs.get("hand").map(|s| s.trim()) {
        Some(v) if !v.is_empty() => v.parse().unwrap_or(1.0),
        _ => 0.0,
    }
}

impl Call {
    fn snapshot(&self) -> MediaState {
        let hub = video::hub();
        let lp = self.room.local_participant();
        let lid = lp.identity().to_string();
        let user = mxid(&lp.name(), &lid);
        let mic = self.mic.as_ref().is_some_and(|(t, _)| !t.is_muted());
        let me = Participant {
            id: lid.clone(),
            name: short(&user),
            user,
            local: true,
            mic,
            cam: self.cam.is_some(),
            screen: self.screen.is_some(),
            speaking: mic && self.speaking.contains(&lid),
            hand: hand_of(&lp.attributes()),
            cam_url: self.cam.as_ref().map(|v| hub.url(v.slot)),
            screen_url: self.screen.as_ref().map(|v| hub.url(v.slot)),
        };
        let mut remote: Vec<_> = self.room.remote_participants().into_values().collect();
        remote.sort_by_key(|p| (p.joined_at(), p.identity().to_string()));
        let mut participants = vec![me.clone()];
        for p in remote {
            let id = p.identity().to_string();
            let user = mxid(&p.name(), &id);
            let (mut mic, mut cam, mut screen) = (false, false, false);
            for publication in p.track_publications().values() {
                let on = !publication.is_muted();
                match publication.source() {
                    TrackSource::Microphone => mic |= on,
                    TrackSource::Camera => cam |= on,
                    TrackSource::Screenshare => screen |= on,
                    _ => {}
                }
            }
            let url = |want_screen: bool| {
                self.remote
                    .values()
                    .find(|v| v.identity == id && v.screen == want_screen)
                    .map(|v| hub.url(v.slot))
            };
            participants.push(Participant {
                name: short(&user),
                user,
                local: false,
                mic,
                cam,
                screen,
                speaking: mic && self.is_speaking(&id),
                hand: hand_of(&p.attributes()),
                cam_url: if cam { url(false) } else { None },
                screen_url: if screen { url(true) } else { None },
                id,
            });
        }
        MediaState {
            status: self.status.into(),
            mic: me.mic,
            cam: me.cam,
            screen: me.screen,
            hand: me.hand > 0.0,
            participants,
            quality: match self.quality {
                Some(ConnectionQuality::Excellent) => "excellent",
                Some(ConnectionQuality::Good) => "good",
                Some(ConnectionQuality::Poor) => "poor",
                Some(ConnectionQuality::Lost) => "lost",
                None => "",
            }
            .into(),
            // Niente ping sul nativo: `Room::get_stats` di libwebrtc 0.4.2 fa `unwrap()` sul
            // JSON delle statistiche dentro una callback C++ e, quando il JSON non è valido
            // («key must be a string»), il panic chiude l'app con SIGABRT.
            rtt: 0,
        }
    }

    /// Per i remoti con un misuratore vale la misura locale, altrimenti il server.
    fn is_speaking(&self, identity: &str) -> bool {
        if self.meters.values().any(|(who, _)| who == identity) {
            self.heard.contains(identity)
        } else {
            self.speaking.contains(identity)
        }
    }

    fn add_meter(
        &mut self,
        identity: String,
        sid: TrackSid,
        track: RemoteAudioTrack,
        me: mpsc::UnboundedSender<Cmd>,
    ) {
        self.remove_meter(&sid);
        apply_user_mute(&identity, &track);
        self.audio_tracks
            .insert(sid.clone(), (identity.clone(), track.clone()));
        let task = tokio::spawn(meter(track, identity.clone(), me));
        self.meters.insert(sid, (identity, task));
    }

    fn apply_user_audio(&self) {
        for (identity, track) in self.audio_tracks.values() {
            apply_user_mute(identity, track);
        }
    }

    fn remove_meter(&mut self, sid: &TrackSid) {
        self.audio_tracks.remove(sid);
        if let Some((who, task)) = self.meters.remove(sid) {
            task.abort();
            if !self.meters.values().any(|(w, _)| *w == who) {
                self.heard.remove(&who);
            }
        }
    }

    fn hand(&self) -> f64 {
        hand_of(&self.room.local_participant().attributes())
    }

    async fn set_hand(&self, up: bool) -> Result<(), String> {
        let v = if up {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis().to_string())
                .unwrap_or_else(|_| "1".into())
        } else {
            String::new()
        };
        self.room
            .local_participant()
            .set_attributes(HashMap::from([("hand".to_string(), v)]))
            .await
            .map_err(|e| e.to_string())
    }

    async fn toggle(
        &mut self,
        what: Toggle,
        me: mpsc::UnboundedSender<Cmd>,
    ) -> Result<bool, String> {
        match what {
            Toggle::Mic => match &self.mic {
                Some((t, _)) if t.is_muted() => {
                    t.unmute();
                    Ok(true)
                }
                Some((t, _)) => {
                    t.mute();
                    Ok(false)
                }
                None => self.publish_mic().await.map(|_| true),
            },
            Toggle::Cam => {
                if let Some(v) = self.cam.take() {
                    self.unpublish(v).await;
                    Ok(false)
                } else {
                    self.start_cam().await.map(|_| true)
                }
            }
            Toggle::Screen => {
                if self.screen.is_some() {
                    self.stop_screen().await;
                    Ok(false)
                } else {
                    match self.start_screen(me).await {
                        Ok(()) => Ok(true),
                        // Selettore chiuso: non è un errore.
                        Err(e) if e == "condivisione annullata" => Ok(false),
                        Err(e) => Err(e),
                    }
                }
            }
            Toggle::Hand => {
                let up = self.hand() == 0.0;
                self.set_hand(up).await.map(|_| up)
            }
        }
    }

    async fn publish_mic(&mut self) -> Result<(), String> {
        let audio = match &self.audio {
            Some(a) => a.clone(),
            None => {
                let a = PlatformAudio::new().map_err(|e| e.to_string())?;
                self.audio = Some(a.clone());
                self.apply_prefs(self.prefs.clone());
                a
            }
        };
        let track = LocalAudioTrack::create_audio_track("microphone", audio.rtc_source());
        let publication = self
            .room
            .local_participant()
            .publish_track(
                LocalTrack::Audio(track.clone()),
                TrackPublishOptions {
                    source: TrackSource::Microphone,
                    dtx: true,
                    red: true,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| e.to_string())?;
        self.mic = Some((track, publication.sid()));
        Ok(())
    }

    async fn start_cam(&mut self) -> Result<(), String> {
        let id = self.prefs.video_input.clone();
        let (dev, w, h, fourcc) = tokio::task::spawn_blocking(move || camera::Camera::open(&id))
            .await
            .map_err(|e| e.to_string())??;
        let source = NativeVideoSource::new(
            VideoResolution {
                width: w,
                height: h,
            },
            false,
        );
        let (slot, preview) = video::hub().create();
        let cam = camera::Camera::start(dev, (w, h, fourcc), Some(source.clone()), preview);
        let track = LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source));
        let res = self
            .room
            .local_participant()
            .publish_track(
                LocalTrack::Video(track),
                TrackPublishOptions {
                    source: TrackSource::Camera,
                    simulcast: true,
                    // Più banda dei predefiniti (1,7 Mbps a 720p) e uno strato intermedio
                    // a 540p invece di 360p: i riquadri medi non scendono a 360p.
                    video_encoding: Some(VideoEncoding {
                        max_bitrate: if w >= 1280 { 2_500_000 } else { 1_200_000 },
                        max_framerate: 30.0,
                    }),
                    simulcast_layers: (w >= 1280).then(|| {
                        vec![livekit::options::video::H180, livekit::options::video::H540]
                    }),
                    ..Default::default()
                },
            )
            .await;
        match res {
            Ok(p) => {
                self.cam = Some(LocalVideo {
                    sid: p.sid(),
                    slot,
                    _capture: Box::new(cam),
                    screen_id: 0,
                });
                Ok(())
            }
            Err(e) => {
                video::hub().remove(slot);
                Err(e.to_string())
            }
        }
    }

    async fn start_screen(&mut self, me: mpsc::UnboundedSender<Cmd>) -> Result<(), String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (slot, preview) = video::hub().create();
        let fps = self.prefs.screen_fps();
        let (cap, ready, setter) = screen::start(preview, fps, move || {
            let _ = me.send(Cmd::ScreenEnded(id));
        });
        let (w, h) = match ready.await {
            Ok(Ok(dims)) => dims,
            Ok(Err(e)) => {
                video::hub().remove(slot);
                return Err(e);
            }
            Err(_) => {
                video::hub().remove(slot);
                return Err("cattura dello schermo interrotta".into());
            }
        };
        let source = NativeVideoSource::new(
            VideoResolution {
                width: w,
                height: h,
            },
            true,
        );
        setter.set_source(source.clone());
        let track =
            LocalVideoTrack::create_video_track("screen_share", RtcVideoSource::Native(source));
        let res = self
            .room
            .local_participant()
            .publish_track(
                LocalTrack::Video(track),
                TrackPublishOptions {
                    source: TrackSource::Screenshare,
                    video_codec: VideoCodec::VP9,
                    simulcast: true,
                    // Senza, l'SDK usa 15 fps e uno strato ridotto a 3 fps: chi guarda in un
                    // riquadro piccolo (o con poca banda) vede quasi un'immagine ferma.
                    video_encoding: Some(VideoEncoding {
                        max_bitrate: if fps >= 30 { 4_000_000 } else { 2_500_000 },
                        max_framerate: fps as f64,
                    }),
                    simulcast_layers: Some(vec![screenshare::H720_FPS15]),
                    degradation_preference: Some(if fps >= 30 {
                        DegradationPreference::MaintainFramerate
                    } else {
                        DegradationPreference::MaintainResolution
                    }),
                    ..Default::default()
                },
            )
            .await;
        match res {
            Ok(p) => {
                self.screen = Some(LocalVideo {
                    sid: p.sid(),
                    slot,
                    _capture: Box::new(cap),
                    screen_id: id,
                });
                Ok(())
            }
            Err(e) => {
                video::hub().remove(slot);
                Err(e.to_string())
            }
        }
    }

    async fn stop_screen(&mut self) {
        if let Some(v) = self.screen.take() {
            self.unpublish(v).await;
        }
    }

    async fn unpublish(&self, v: LocalVideo) {
        let _ = self.room.local_participant().unpublish_track(&v.sid).await;
        video::hub().remove(v.slot);
        drop(v);
    }

    fn add_remote_video(
        &mut self,
        identity: String,
        publication: &RemoteTrackPublication,
        track: RemoteVideoTrack,
    ) {
        let sid = publication.sid();
        self.remove_remote_video(&sid);
        let screen = publication.source() == TrackSource::Screenshare;
        let (slot, out) = video::hub().create();
        let task = tokio::spawn(pump_remote(track, publication.clone(), out, screen));
        self.remote.insert(
            sid,
            RemoteVideo {
                identity,
                screen,
                slot,
                task,
            },
        );
    }

    fn remove_remote_video(&mut self, sid: &TrackSid) {
        if let Some(v) = self.remote.remove(sid) {
            v.task.abort();
            video::hub().remove(v.slot);
        }
    }

    fn apply_prefs(&mut self, p: Prefs) {
        if let Some(a) = &self.audio {
            if (p.audio_input != self.prefs.audio_input || self.mic.is_none())
                && let Some(d) = a.recording_devices().find(|d| d.name == p.audio_input)
            {
                let r = if self.mic.is_some() {
                    a.switch_recording_device(&d.id)
                } else {
                    a.set_recording_device(&d.id)
                };
                if let Err(e) = r {
                    tracing::warn!("microfono {}: {e}", d.name);
                }
            }
            if let Some(d) = a.playout_devices().find(|d| d.name == p.audio_output)
                && let Err(e) = a.switch_playout_device(&d.id)
            {
                tracing::warn!("uscita audio {}: {e}", d.name);
            }
            let _ = a.configure_audio_processing(AudioProcessingOptions {
                echo_cancellation: p.echo_cancellation,
                noise_suppression: p.noise_suppression,
                auto_gain_control: p.auto_gain_control,
                prefer_hardware_processing: false,
            });
        }
        self.prefs = p;
    }

    async fn close(mut self) {
        for sid in self.remote.keys().cloned().collect::<Vec<_>>() {
            self.remove_remote_video(&sid);
        }
        for (_, (_, task)) in self.meters.drain() {
            task.abort();
        }
        for v in [self.cam.take(), self.screen.take()].into_iter().flatten() {
            video::hub().remove(v.slot);
        }
        let _ = self.room.close().await;
        // Il drop di `audio` rilascia microfono e casse.
    }
}

/// Strato simulcast adatto a un riquadro largo `w` pixel (0 = sconosciuto).
fn quality_for(w: u32, screen: bool) -> VideoQuality {
    match (w, screen) {
        (0, _) => VideoQuality::High,
        // Gli schermi hanno solo 720p15 e l'originale: il primo basta nei riquadri piccoli.
        (w, true) if w <= 640 => VideoQuality::Low,
        (_, true) => VideoQuality::High,
        (w, false) if w <= 400 => VideoQuality::Low,
        (w, false) if w <= 1000 => VideoQuality::Medium,
        _ => VideoQuality::High,
    }
}

/// Riceve i fotogrammi di una traccia remota e li mette nello slot in JPEG, alla
/// misura del riquadro e solo se qualcuno guarda: al massimo ~20 fps (12 nei riquadri
/// piccoli, 10 per gli schermi). Chiede anche al server lo strato simulcast adatto.
async fn pump_remote(
    track: RemoteVideoTrack,
    publication: RemoteTrackPublication,
    slot: Arc<video::Slot>,
    screen: bool,
) {
    let mut stream = NativeVideoStream::new(track.rtc_track());
    let busy = Arc::new(AtomicBool::new(false));
    let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1);
    let mut quality = None;
    while let Some(frame) = stream.next().await {
        let want = slot.want();
        let q = quality_for(want, screen);
        if quality != Some(q) && publication.simulcasted() {
            publication.set_video_quality(q);
            quality = Some(q);
        }
        let every = std::time::Duration::from_millis(match (screen, want) {
            (true, _) => 100,
            (false, w) if w > 0 && w <= 480 => 83,
            _ => 50,
        });
        if !slot.wanted() || busy.load(Ordering::Relaxed) || last.elapsed() < every {
            continue;
        }
        last = std::time::Instant::now();
        busy.store(true, Ordering::Relaxed);
        let (slot, busy) = (slot.clone(), busy.clone());
        tokio::task::spawn_blocking(move || {
            let mut i420 = frame.buffer.to_i420();
            let cap = if screen { 1920 } else { 1280 };
            if let Some(j) = video::encode_i420(&mut i420, slot.width(cap)) {
                slot.push(j);
            }
            busy.store(false, Ordering::Relaxed);
        });
    }
}

/// Soglia (RMS, 0..1) oltre la quale un blocco di audio conta come voce.
const SPEAK_RMS: f64 = 0.02;
/// Per quanto si resta «in voce» dopo l'ultimo blocco sopra soglia.
const SPEAK_HOLD: std::time::Duration = std::time::Duration::from_millis(400);

/// Misura il volume di un microfono remoto (audio già decodificato per le casse) e
/// avvisa l'attore quando la persona inizia o smette di parlare.
async fn meter(track: RemoteAudioTrack, identity: String, me: mpsc::UnboundedSender<Cmd>) {
    let mut stream = NativeAudioStream::new(track.rtc_track(), 16_000, 1);
    let mut loud_at: Option<std::time::Instant> = None;
    let mut on = false;
    let (mut sum, mut n) = (0f64, 0usize);
    loop {
        // Senza fotogrammi (traccia ferma) si considera silenzio.
        let frame =
            tokio::time::timeout(std::time::Duration::from_millis(200), stream.next()).await;
        match frame {
            Ok(Some(f)) => {
                for &s in f.data.iter() {
                    let v = s as f64 / 32768.0;
                    sum += v * v;
                }
                n += f.data.len();
                // Blocchi di ~50 ms (5 fotogrammi da 10 ms).
                if n < 800 {
                    continue;
                }
                if (sum / n as f64).sqrt() > SPEAK_RMS {
                    loud_at = Some(std::time::Instant::now());
                }
                (sum, n) = (0.0, 0);
            }
            Ok(None) => break,
            Err(_) => {}
        }
        let now_on = loud_at.is_some_and(|t| t.elapsed() < SPEAK_HOLD);
        if now_on != on {
            on = now_on;
            if me.send(Cmd::Speaking(identity.clone(), on)).is_err() {
                break;
            }
        }
    }
    if on {
        let _ = me.send(Cmd::Speaking(identity, false));
    }
}

async fn list_devices(audio: Option<PlatformAudio>) -> serde_json::Value {
    let audio = audio.or_else(|| PlatformAudio::new().ok());
    let (mut ins, mut outs) = (Vec::new(), Vec::new());
    if let Some(a) = &audio {
        // L'id è il nome: gli indici cambiano quando si collega o stacca qualcosa.
        for d in a.recording_devices() {
            if !d.name.starts_with("default:") {
                ins.push(serde_json::json!({ "id": d.name, "label": d.name }));
            }
        }
        for d in a.playout_devices() {
            if !d.name.starts_with("default:") {
                outs.push(serde_json::json!({ "id": d.name, "label": d.name }));
            }
        }
    }
    let cams = tokio::task::spawn_blocking(camera::list)
        .await
        .unwrap_or_default();
    serde_json::json!({
        "supported": true,
        "labels": true,
        "sinks": audio.is_some(),
        "audioinput": ins,
        "videoinput": cams,
        "audiooutput": outs,
    })
}
