//! Camera via V4L2 per le chiamate native (desktop Linux).
//!
//! Si preferisce MJPEG a 1280×720, o 1920×1080 in alta qualità se la camera lo offre
//! (le webcam USB danno 30 fps solo così); in alternativa YUYV a 640×480. I fotogrammi vanno al `NativeVideoSource` della
//! traccia e, per l'anteprima locale, allo slot video: con MJPEG il JPEG della
//! camera si passa così com'è, senza ricodificarlo. Con un effetto attivo
//! ([`effects`](super::effects)) l'anteprima si ricodifica sempre, così mostra lo
//! sfondo elaborato.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use livekit::webrtc::{
    prelude::{VideoFrame, VideoRotation},
    video_source::native::NativeVideoSource,
};
use v4l::{
    Device, FourCC, buffer::Type, io::traits::CaptureStream, prelude::MmapStream, video::Capture,
};

use super::{
    effects,
    video::{self, Slot},
};

#[derive(Clone, Debug, serde::Serialize)]
pub struct CameraInfo {
    pub id: String,
    pub label: String,
}

const MJPG: &[u8; 4] = b"MJPG";
const YUYV: &[u8; 4] = b"YUYV";

/// Camere utilizzabili: i nodi `/dev/video*` che catturano in MJPEG o YUYV.
/// Una webcam espone più nodi (metadati, IR): si tengono solo quelli giusti.
pub fn list() -> Vec<CameraInfo> {
    let mut out: Vec<CameraInfo> = Vec::new();
    let mut nodes = v4l::context::enum_devices();
    nodes.sort_by_key(|n| n.index());
    for node in nodes {
        let Ok(dev) = Device::with_path(node.path()) else {
            continue;
        };
        let Ok(formats) = dev.enum_formats() else {
            continue;
        };
        if !formats
            .iter()
            .any(|f| &f.fourcc.repr == MJPG || &f.fourcc.repr == YUYV)
        {
            continue;
        }
        let label = node
            .name()
            .unwrap_or_else(|| node.path().display().to_string());
        // Stesso nome già visto (es. due nodi della stessa camera con formati video).
        if out.iter().any(|c| c.label == label) {
            continue;
        }
        out.push(CameraInfo {
            id: node.path().display().to_string(),
            label,
        });
    }
    out
}

/// La camera offre questa misura nel formato `fourcc`?
fn offers(dev: &Device, fourcc: &[u8; 4], w: u32, h: u32) -> bool {
    use v4l::framesize::FrameSizeEnum;
    dev.enum_framesizes(FourCC::new(fourcc))
        .unwrap_or_default()
        .into_iter()
        .any(|f| match f.size {
            FrameSizeEnum::Discrete(d) => d.width == w && d.height == h,
            FrameSizeEnum::Stepwise(s) => {
                (s.min_width..=s.max_width).contains(&w)
                    && (s.min_height..=s.max_height).contains(&h)
            }
        })
}

pub struct Camera {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Camera {
    /// Apre la camera (`id` = percorso del dispositivo; vuoto = la prima) e
    /// restituisce la risoluzione con cui creare la sorgente. Con `hd` chiede 1080p,
    /// se la camera lo offre in MJPEG.
    pub fn open(id: &str, hd: bool) -> Result<(Device, u32, u32, [u8; 4]), String> {
        let cams = list();
        let path = if !id.is_empty() && cams.iter().any(|c| c.id == id) {
            id.to_string()
        } else {
            cams.first()
                .map(|c| c.id.clone())
                .ok_or("nessuna camera trovata")?
        };
        let dev = Device::with_path(&path).map_err(|e| format!("{path}: {e}"))?;
        let formats = dev.enum_formats().map_err(|e| e.to_string())?;
        let has = |c: &[u8; 4]| formats.iter().any(|f| &f.fourcc.repr == c);
        let mut fmt = dev.format().map_err(|e| e.to_string())?;
        if has(MJPG) {
            let (w, h) = if hd && offers(&dev, MJPG, 1920, 1080) {
                (1920, 1080)
            } else {
                (1280, 720)
            };
            fmt.fourcc = FourCC::new(MJPG);
            fmt.width = w;
            fmt.height = h;
        } else {
            fmt.fourcc = FourCC::new(YUYV);
            fmt.width = 640;
            fmt.height = 480;
        }
        let fmt = dev.set_format(&fmt).map_err(|e| e.to_string())?;
        Ok((dev, fmt.width, fmt.height, fmt.fourcc.repr))
    }

    /// Avvia la cattura in un thread dedicato. Senza `source` (anteprima delle
    /// impostazioni) i fotogrammi vanno solo allo slot.
    pub fn start(
        dev: Device,
        (w, h, fourcc): (u32, u32, [u8; 4]),
        source: Option<NativeVideoSource>,
        preview: Arc<Slot>,
    ) -> Camera {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("fax-camera".into())
            .spawn(move || {
                if let Err(e) = run(dev, w, h, fourcc, source, preview, s) {
                    tracing::warn!("camera: {e}");
                }
            })
            .ok();
        Camera { stop, thread }
    }
}

impl Camera {
    /// Ferma la cattura e aspetta (al massimo `max`) che il dispositivo sia rilasciato,
    /// così si può riaprire subito.
    pub fn stop_wait(mut self, max: Duration) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = t.join();
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(max);
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            // Il thread esce al prossimo fotogramma (≤ 1/30 s); non lo si aspetta
            // se la camera si è bloccata.
            let _ = std::thread::spawn(move || t.join());
        }
    }
}

fn run(
    dev: Device,
    w: u32,
    h: u32,
    fourcc: [u8; 4],
    source: Option<NativeVideoSource>,
    preview: Arc<Slot>,
    stop: Arc<AtomicBool>,
) -> Result<(), String> {
    let mut stream =
        MmapStream::with_buffers(&dev, Type::VideoCapture, 4).map_err(|e| e.to_string())?;
    let stride = dev.format().map(|f| f.stride).unwrap_or(w * 2).max(w * 2);
    let mut last_preview = Instant::now() - Duration::from_secs(1);
    let mut effects = effects::Processor::default();
    while !stop.load(Ordering::Relaxed) {
        let (data, meta) = stream.next().map_err(|e| e.to_string())?;
        let used = (meta.bytesused as usize).min(data.len());
        let data = &data[..used];
        // Anteprima a ~15 fps: basta per vedersi e costa la metà alla webview.
        let show = preview.wanted() && last_preview.elapsed() >= Duration::from_millis(66);
        let fx = effects.active();
        // Il JPEG della camera si passa così com'è solo se il riquadro è grande quanto
        // lui e non c'è un effetto; altrimenti si ricodifica alla misura del riquadro.
        let want = preview.want();
        let raw_ok = &fourcc == MJPG && !fx && (want == 0 || want * 4 >= w * 3);
        let mut i420 = if &fourcc == MJPG {
            let mut dec =
                zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(data));
            dec.set_options(
                zune_jpeg::zune_core::options::DecoderOptions::default()
                    .jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::RGBA),
            );
            let Ok(rgba) = dec.decode() else { continue };
            let Some((dw, dh)) = dec.dimensions() else {
                continue;
            };
            if show && raw_ok {
                preview.push(data.to_vec());
                last_preview = Instant::now();
            }
            video::rgba_to_i420(&rgba, dw as u32, dh as u32)
        } else {
            video::yuyv_to_i420(data, stride, w, h)
        };
        if fx {
            effects.apply(&mut i420);
        }
        if show && !raw_ok {
            if let Some(j) = video::encode_i420(&mut i420, preview.width(1280)) {
                preview.push(j);
            }
            last_preview = Instant::now();
        }
        let Some(source) = &source else { continue };
        let frame = VideoFrame {
            rotation: VideoRotation::VideoRotation0,
            timestamp_us: 0,
            frame_metadata: None,
            buffer: i420,
        };
        source.capture_frame(&frame);
    }
    Ok(())
}
