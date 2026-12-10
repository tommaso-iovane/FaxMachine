//! Condivisione schermo per le chiamate native (desktop Linux).
//!
//! Usa il `DesktopCapturer` di libwebrtc: su Wayland passa dal portale xdg
//! (ScreenCast + PipeWire), che mostra il selettore di schermo o finestra del
//! sistema; su X11 cattura lo schermo intero. Le risposte D-Bus del portale
//! arrivano sul contesto GLib predefinito, che gira già nel loop GTK dell'app.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use livekit::webrtc::{
    desktop_capturer::{
        CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
    },
    prelude::{VideoFrame, VideoRotation},
    video_source::native::NativeVideoSource,
};
use tokio::sync::oneshot;

use super::video::{self, Slot};

pub struct Screen {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = std::thread::spawn(move || t.join());
        }
    }
}

/// Esito dell'avvio: la risoluzione del primo fotogramma, oppure l'errore.
pub type Started = Result<(u32, u32), String>;

/// Avvia la cattura. `ready` riceve la risoluzione al primo fotogramma (dopo la
/// scelta nel selettore) o un errore se l'utente annulla. I fotogrammi vanno a
/// `source` quando viene impostata con `set_source`.
/// `on_end` si chiama se la cattura finisce da sola (es. condivisione chiusa dal
/// sistema), non quando la si ferma con il drop di [`Screen`].
pub fn start(
    preview: Arc<Slot>,
    fps: u64,
    on_end: impl FnOnce() + Send + 'static,
) -> (Screen, oneshot::Receiver<Started>, SourceSetter) {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = oneshot::channel();
    let (src_tx, src_rx) = mpsc::channel::<NativeVideoSource>();
    let s = stop.clone();
    let thread = std::thread::Builder::new()
        .name("fax-screen".into())
        .spawn(move || {
            run(s.clone(), fps, ready_tx, src_rx, preview);
            if !s.load(Ordering::Relaxed) {
                on_end();
            }
        })
        .ok();
    (Screen { stop, thread }, ready_rx, SourceSetter(src_tx))
}

pub struct SourceSetter(mpsc::Sender<NativeVideoSource>);

impl SourceSetter {
    pub fn set_source(self, s: NativeVideoSource) {
        let _ = self.0.send(s);
    }
}

fn run(
    stop: Arc<AtomicBool>,
    fps: u64,
    ready: oneshot::Sender<Started>,
    src_rx: mpsc::Receiver<NativeVideoSource>,
    preview: Arc<Slot>,
) {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let kind = if wayland {
        DesktopCaptureSourceType::Generic
    } else {
        DesktopCaptureSourceType::Screen
    };
    let mut opts = DesktopCapturerOptions::new(kind);
    opts.set_include_cursor(true);
    let Some(mut cap) = DesktopCapturer::new(opts) else {
        let _ = ready.send(Err("cattura dello schermo non disponibile".into()));
        return;
    };
    // Su X11 si sceglie la prima sorgente; su Wayland decide il portale.
    let source = if wayland {
        None
    } else {
        cap.get_source_list().into_iter().next()
    };

    // Il callback gira dentro `capture_frame`, nello stesso thread.
    let (frame_tx, frame_rx) = mpsc::channel::<Result<(Vec<u8>, u32, u32, u32), bool>>();
    cap.start_capture(source, move |res| {
        let msg = match res {
            Ok(f) => Ok((
                f.data().to_vec(),
                f.stride(),
                f.width().max(0) as u32,
                f.height().max(0) as u32,
            )),
            Err(e) => Err(e == CaptureError::Permanent),
        };
        let _ = frame_tx.send(msg);
    });

    let mut ready = Some(ready);
    let started = Instant::now();
    let mut rtc: Option<NativeVideoSource> = None;
    let mut last_preview = Instant::now() - Duration::from_secs(10);
    // Fotogrammi al secondo inviati (preferenza «Condivisione schermo»); l'anteprima
    // locale ne usa molti meno.
    let period = Duration::from_millis(1000 / fps.clamp(1, 60));
    while !stop.load(Ordering::Relaxed) {
        let t0 = Instant::now();
        cap.capture_frame();
        while let Ok(msg) = frame_rx.try_recv() {
            match msg {
                Ok((data, stride, w, h)) if w > 1 && h > 1 => {
                    if let Some(r) = ready.take() {
                        let _ = r.send(Ok((w, h)));
                    }
                    if rtc.is_none() {
                        rtc = src_rx.try_recv().ok();
                    }
                    // Dimensioni pari: lo richiede l'I420.
                    let (w, h) = (w & !1, h & !1);
                    let mut i420 = video::bgra_to_i420(&data, stride, w, h);
                    if preview.wanted() && last_preview.elapsed() >= Duration::from_millis(500) {
                        last_preview = Instant::now();
                        if let Some(j) = video::encode_i420(&mut i420, preview.width(1280)) {
                            preview.push(j);
                        }
                    }
                    if let Some(src) = &rtc {
                        src.capture_frame(&VideoFrame {
                            rotation: VideoRotation::VideoRotation0,
                            timestamp_us: 0,
                            frame_metadata: None,
                            buffer: i420,
                        });
                    }
                }
                Ok(_) => {}
                Err(true) => {
                    // Selettore annullato o condivisione chiusa dal sistema.
                    if let Some(r) = ready.take() {
                        let _ = r.send(Err("condivisione annullata".into()));
                    }
                    return;
                }
                Err(false) => {}
            }
        }
        if ready.is_some() && started.elapsed() > Duration::from_secs(120) {
            if let Some(r) = ready.take() {
                let _ = r.send(Err("nessuno schermo scelto".into()));
            }
            return;
        }
        if let Some(rest) = period.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}
