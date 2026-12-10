//! Video dalle chiamate native alla webview.
//!
//! WebKitGTK non può ricevere tracce WebRTC, quindi ogni riquadro video è un
//! `<img>` che punta a un flusso MJPEG (`multipart/x-mixed-replace`) servito da
//! un piccolo server HTTP su `127.0.0.1`. Ogni flusso ha uno «slot»: chi produce
//! i fotogrammi (traccia remota, camera, schermo) ci mette l'ultimo JPEG e le
//! connessioni aperte lo spediscono. Gli URL contengono un segreto casuale, così
//! altri processi della macchina non possono guardare le chiamate.
//!
//! Decodificare JPEG grandi a 20 fps costa molta CPU alla webview: `call.js` comunica
//! la larghezza a cui mostra ogni riquadro (`/s/<segreto>/<id>/<px>`) e i fotogrammi
//! si codificano a quella misura, non a quella della sorgente.

use std::{
    collections::HashMap,
    hash::{BuildHasher, Hasher},
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use livekit::webrtc::{
    native::yuv_helper,
    prelude::{I420Buffer, VideoFormatType},
    video_frame::{VideoBuffer, native::VideoFrameBufferExt},
};

const BOUNDARY: &str = "faxframe";

#[derive(Default)]
struct SlotInner {
    seq: u64,
    jpeg: Option<Arc<Vec<u8>>>,
    closed: bool,
}

/// L'ultimo fotogramma di un flusso video.
#[derive(Default)]
pub struct Slot {
    inner: Mutex<SlotInner>,
    cv: Condvar,
    viewers: AtomicUsize,
    /// Larghezza (pixel del dispositivo) del riquadro che lo mostra; 0 = sconosciuta.
    want_w: AtomicU32,
}

impl Slot {
    /// Pubblica un nuovo fotogramma JPEG.
    pub fn push(&self, jpeg: Vec<u8>) {
        let mut g = self.inner.lock().unwrap();
        g.seq += 1;
        g.jpeg = Some(Arc::new(jpeg));
        self.cv.notify_all();
    }

    /// Vale la pena codificare solo se qualcuno guarda.
    pub fn wanted(&self) -> bool {
        self.viewers.load(Ordering::Relaxed) > 0
    }

    /// Larghezza a cui codificare, al massimo `cap`.
    pub fn width(&self, cap: u32) -> u32 {
        match self.want_w.load(Ordering::Relaxed) {
            0 => cap,
            w => w.clamp(160, cap),
        }
    }

    /// Larghezza chiesta dalla webview (0 = sconosciuta).
    pub fn want(&self) -> u32 {
        self.want_w.load(Ordering::Relaxed)
    }

    fn close(&self) {
        self.inner.lock().unwrap().closed = true;
        self.cv.notify_all();
    }

    /// Attende un fotogramma più recente di `seen`; `None` se lo slot è chiuso.
    fn next(&self, seen: u64) -> Option<(u64, Option<Arc<Vec<u8>>>)> {
        let mut g = self.inner.lock().unwrap();
        loop {
            if g.closed {
                return None;
            }
            if g.seq != seen {
                return Some((g.seq, g.jpeg.clone()));
            }
            // Con il timeout si rimanda l'ultimo fotogramma: così una connessione
            // chiusa dal client si nota anche se il video è fermo.
            let (ng, to) = self.cv.wait_timeout(g, Duration::from_secs(2)).unwrap();
            g = ng;
            if to.timed_out() && !g.closed {
                return Some((g.seq, g.jpeg.clone()));
            }
        }
    }
}

pub struct Hub {
    port: u16,
    secret: String,
    next_id: AtomicU64,
    slots: Mutex<HashMap<u64, Arc<Slot>>>,
}

impl Hub {
    /// Crea uno slot nuovo e restituisce il suo id e l'URL da dare alla webview.
    pub fn create(&self) -> (u64, Arc<Slot>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let slot = Arc::new(Slot::default());
        self.slots.lock().unwrap().insert(id, slot.clone());
        (id, slot)
    }

    pub fn remove(&self, id: u64) {
        if let Some(s) = self.slots.lock().unwrap().remove(&id) {
            s.close();
        }
    }

    pub fn url(&self, id: u64) -> String {
        format!("http://127.0.0.1:{}/v/{}/{id}", self.port, self.secret)
    }

    fn get(&self, id: u64) -> Option<Arc<Slot>> {
        self.slots.lock().unwrap().get(&id).cloned()
    }
}

/// Il server dei flussi, avviato alla prima richiesta.
pub fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").expect("server video locale");
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        std::thread::Builder::new()
            .name("fax-video-http".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    let _ = std::thread::Builder::new()
                        .name("fax-video-conn".into())
                        .spawn(move || serve(conn));
                }
            })
            .expect("thread del server video");
        Hub {
            port,
            secret: random_secret(),
            next_id: AtomicU64::new(0),
            slots: Mutex::new(HashMap::new()),
        }
    })
}

fn random_secret() -> String {
    let mut out = String::new();
    for i in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn serve(mut conn: TcpStream) {
    let _ = conn.set_nodelay(true);
    let mut line = String::new();
    {
        let mut r = BufReader::new(&conn);
        if r.read_line(&mut line).is_err() {
            return;
        }
        // Il resto delle intestazioni non serve.
        let mut h = String::new();
        while r.read_line(&mut h).map(|n| n > 2).unwrap_or(false) {
            h.clear();
        }
    }
    let path = line.split_whitespace().nth(1).unwrap_or("");
    let hub = hub();
    // `/s/<segreto>/<id>/<larghezza>`: misura del riquadro.
    if let Some(rest) = path.strip_prefix("/s/") {
        let mut it = rest.split('/');
        let ok = it.next() == Some(hub.secret.as_str());
        let slot = it.next().and_then(|id| id.parse::<u64>().ok());
        let w = it.next().and_then(|w| w.parse::<u32>().ok());
        let status = match (ok, slot.and_then(|id| hub.get(id)), w) {
            (true, Some(slot), Some(w)) => {
                slot.want_w.store(w.min(4096), Ordering::Relaxed);
                "204 No Content"
            }
            _ => "404 Not Found",
        };
        let _ = conn.write_all(
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        );
        return;
    }
    let slot = path
        .strip_prefix("/v/")
        .and_then(|p| p.split_once('/'))
        .filter(|(s, _)| *s == hub.secret)
        .and_then(|(_, id)| id.split('?').next()?.parse::<u64>().ok())
        .and_then(|id| hub.get(id));
    let Some(slot) = slot else {
        let _ = conn
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\n\
         Cache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n"
    );
    if conn.write_all(head.as_bytes()).is_err() {
        return;
    }
    slot.viewers.fetch_add(1, Ordering::Relaxed);
    let mut seen = 0;
    while let Some((seq, jpeg)) = slot.next(seen) {
        seen = seq;
        let Some(jpeg) = jpeg else { continue };
        let part = format!(
            "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            jpeg.len()
        );
        if conn.write_all(part.as_bytes()).is_err()
            || conn.write_all(&jpeg).is_err()
            || conn.write_all(b"\r\n").is_err()
        {
            break;
        }
    }
    slot.viewers.fetch_sub(1, Ordering::Relaxed);
}

// ---------- conversioni ----------

/// Codifica un fotogramma in JPEG, rimpicciolendolo se è più largo di `max_w`.
pub fn encode_i420(buf: &mut I420Buffer, max_w: u32) -> Option<Vec<u8>> {
    let (w, h) = (buf.width(), buf.height());
    if w == 0 || h == 0 {
        return None;
    }
    let scaled;
    let buf: &I420Buffer = if w > max_w {
        let nh = ((h as u64 * max_w as u64 / w as u64) as i32).max(2) & !1;
        scaled = buf.scale(max_w as i32, nh);
        &scaled
    } else {
        buf
    };
    let (w, h) = (buf.width(), buf.height());
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // In libyuv «ABGR» vuol dire byte R, G, B, A in memoria.
    buf.to_argb(VideoFormatType::ABGR, &mut rgba, w * 4, w as i32, h as i32);
    encode_rgba(&rgba, w, h)
}

pub fn encode_rgba(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((w * h / 4) as usize);
    jpeg_encoder::Encoder::new(&mut out, 80)
        .encode(rgba, w as u16, h as u16, jpeg_encoder::ColorType::Rgba)
        .ok()?;
    Some(out)
}

/// RGBA (byte R, G, B, A) → I420.
pub fn rgba_to_i420(rgba: &[u8], w: u32, h: u32) -> I420Buffer {
    let mut buf = I420Buffer::new(w, h);
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data_mut();
    yuv_helper::abgr_to_i420(rgba, w * 4, y, sy, u, su, v, sv, w as i32, h as i32);
    buf
}

/// BGRA (byte B, G, R, A, come i fotogrammi della cattura schermo) → I420.
pub fn bgra_to_i420(bgra: &[u8], stride: u32, w: u32, h: u32) -> I420Buffer {
    let mut buf = I420Buffer::new(w, h);
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data_mut();
    yuv_helper::argb_to_i420(bgra, stride, y, sy, u, su, v, sv, w as i32, h as i32);
    buf
}

/// YUYV 4:2:2 (camere USB senza MJPEG) → I420.
pub fn yuyv_to_i420(src: &[u8], stride: u32, w: u32, h: u32) -> I420Buffer {
    let mut buf = I420Buffer::new(w, h);
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data_mut();
    let (w, h) = (w as usize, h as usize);
    let stride = stride as usize;
    for row in 0..h {
        let line = &src[row * stride..row * stride + w * 2];
        for x in 0..w {
            y[row * sy as usize + x] = line[x * 2];
        }
        if row % 2 == 0 {
            let cr = row / 2;
            for cx in 0..w / 2 {
                u[cr * su as usize + cx] = line[cx * 4 + 1];
                v[cr * sv as usize + cx] = line[cx * 4 + 3];
            }
        }
    }
    buf
}
