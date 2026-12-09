//! Chiamate native per il desktop Linux.
//!
//! La WebKitGTK delle distro è compilata senza WebRTC, quindi `livekit-client`
//! nella webview non può funzionare. Qui il media passa dal SDK Rust di LiveKit:
//!
//! - microfono e casse: `PlatformAudio` (PulseAudio/ALSA, con cancellazione dell'eco);
//! - camera: V4L2 ([`camera`]);
//! - condivisione schermo: portale xdg + PipeWire ([`screen`]);
//! - video verso la webview: flussi MJPEG da `127.0.0.1` ([`video`]).
//!
//! Il motore gira in un thread con un suo runtime tokio e riceve comandi da un
//! canale; lo stato esce come [`MediaState`], lo stesso che `call.js` produce sul
//! web, così la UI della chiamata è la stessa.

mod camera;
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
    webrtc::{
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

pub fn set_prefs(p: Prefs) {
    let _ = engine().tx.send(Cmd::Prefs(p));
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
    speaking: HashSet<String>,
    prefs: Prefs,
    status: &'static str,
}

struct Actor {
    me: mpsc::UnboundedSender<Cmd>,
    state: watch::Sender<MediaState>,
    cancel: watch::Receiver<u64>,
    call: Option<Call>,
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
                let r = self.join(url, token, mic, cam, prefs).await;
                self.emit();
                let _ = reply.send(r);
            }
            Cmd::Leave(reply) => {
                self.end().await;
                let _ = reply.send(());
            }
            Cmd::Toggle(what, reply) => {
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
            Cmd::Devices(reply) => {
                let audio = self.call.as_ref().and_then(|c| c.audio.clone());
                let _ = reply.send(list_devices(audio).await);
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
        opts.adaptive_stream = true;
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
            prefs: Prefs::default(),
            status: "connected",
        };
        call.apply_prefs(prefs);
        // Tracce già presenti al momento dell'ingresso.
        for p in call.room.remote_participants().values() {
            for publication in p.track_publications().values() {
                if let Some(RemoteTrack::Video(t)) = publication.track() {
                    call.add_remote_video(p.identity().to_string(), publication, t);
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
            RoomEvent::TrackUnsubscribed { publication, .. } => {
                c.remove_remote_video(&publication.sid());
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
                c.speaking.remove(&id);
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
            RoomEvent::DataReceived { .. }
            | RoomEvent::ConnectionQualityChanged { .. }
            | RoomEvent::ChatMessage { .. } => return,
            _ => {}
        }
        self.emit();
    }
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
                speaking: mic && self.speaking.contains(&id),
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
        let cam = camera::Camera::start(dev, (w, h, fourcc), source.clone(), preview);
        let track = LocalVideoTrack::create_video_track("camera", RtcVideoSource::Native(source));
        let res = self
            .room
            .local_participant()
            .publish_track(
                LocalTrack::Video(track),
                TrackPublishOptions {
                    source: TrackSource::Camera,
                    simulcast: true,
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
        let task = tokio::spawn(pump_remote(track, out, screen));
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
        for v in [self.cam.take(), self.screen.take()].into_iter().flatten() {
            video::hub().remove(v.slot);
        }
        let _ = self.room.close().await;
        // Il drop di `audio` rilascia microfono e casse.
    }
}

/// Riceve i fotogrammi di una traccia remota e li mette nello slot in JPEG,
/// solo se qualcuno guarda e al massimo a ~20 fps (10 per gli schermi).
async fn pump_remote(track: RemoteVideoTrack, slot: Arc<video::Slot>, screen: bool) {
    let mut stream = NativeVideoStream::new(track.rtc_track());
    let busy = Arc::new(AtomicBool::new(false));
    let every = std::time::Duration::from_millis(if screen { 100 } else { 50 });
    let mut last = std::time::Instant::now() - every;
    while let Some(frame) = stream.next().await {
        if !slot.wanted() || busy.load(Ordering::Relaxed) || last.elapsed() < every {
            continue;
        }
        last = std::time::Instant::now();
        busy.store(true, Ordering::Relaxed);
        let (slot, busy) = (slot.clone(), busy.clone());
        tokio::task::spawn_blocking(move || {
            let mut i420 = frame.buffer.to_i420();
            if let Some(j) = video::encode_i420(&mut i420, if screen { 1920 } else { 1280 }) {
                slot.push(j);
            }
            busy.store(false, Ordering::Relaxed);
        });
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
