//! Anteprime ridotte delle immagini, create al caricamento.
//!
//! In chat e in bacheca si mostra l'anteprima (qualche decina di KB) invece della foto
//! originale (spesso diversi MB): con una connessione lenta è la differenza tra vedere
//! subito la conversazione e aspettare minuti. L'originale si apre con un clic.
//!
//! La riduzione usa il canvas della webview, quindi funziona uguale su web, desktop e
//! mobile senza dipendenze di decodifica in Rust.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use dioxus::prelude::*;

use crate::{
    api::Api,
    matrix::{ChatFile, MediaKind},
};

/// Lato lungo massimo dell'anteprima, in pixel (il riquadro in chat è ~28rem a 2x).
const MAX_SIDE: u32 = 1024;
/// Sotto questa dimensione (e con lati piccoli) l'originale va già bene.
const MIN_BYTES: usize = 200 * 1024;
/// Cartella delle anteprime, dentro la cartella del file (nascosta nella scheda File).
pub const THUMBS_DIR: &str = ".thumbs";

const JS: &str = r#"
const b64 = await dioxus.recv();
const max = await dioxus.recv();
try {
  const bin = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const bmp = await createImageBitmap(new Blob([bin]));
  const scale = Math.min(1, max / Math.max(bmp.width, bmp.height));
  const w = Math.max(1, Math.round(bmp.width * scale));
  const h = Math.max(1, Math.round(bmp.height * scale));
  const c = document.createElement("canvas");
  c.width = w; c.height = h;
  c.getContext("2d").drawImage(bmp, 0, 0, w, h);
  if (bmp.close) bmp.close();
  const enc = (t, q) => new Promise((r) => c.toBlob(r, t, q));
  // Safari/WebKit non codifica WebP: in quel caso toBlob restituisce PNG.
  let blob = await enc("image/webp", 0.8);
  if (!blob || blob.type !== "image/webp") blob = await enc("image/jpeg", 0.82);
  if (!blob) return "";
  const buf = new Uint8Array(await blob.arrayBuffer());
  let s = "";
  for (let i = 0; i < buf.length; i += 0x8000) s += String.fromCharCode.apply(null, buf.subarray(i, i + 0x8000));
  return blob.type + "," + btoa(s);
} catch (_) {
  return "";
}
"#;

/// Serve un'anteprima? Solo per immagini raster grandi (le GIF animate resterebbero
/// ferme, gli SVG sono già leggeri).
fn wanted(file: &ChatFile, bytes: &[u8]) -> bool {
    if file.media() != Some(MediaKind::Image) {
        return false;
    }
    let lower = file.name.to_ascii_lowercase();
    let mt = file.mimetype.as_deref().unwrap_or("");
    if lower.ends_with(".gif") || lower.ends_with(".svg") || mt == "image/gif" || mt.contains("svg")
    {
        return false;
    }
    let big_side = file.w.max(file.h).unwrap_or(0) > MAX_SIDE;
    bytes.len() > MIN_BYTES || big_side
}

/// Riduce l'immagine nella webview. Restituisce (MIME, byte) o `None` se non riesce.
async fn shrink(bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    let ev = document::eval(JS);
    ev.send(B64.encode(bytes)).ok()?;
    ev.send(MAX_SIDE).ok()?;
    let out: String = ev.join().await.ok()?;
    let (mime, data) = out.split_once(',')?;
    let data = B64.decode(data).ok()?;
    Some((mime.to_string(), data))
}

/// Crea e carica l'anteprima di `file` (già caricato), e la annota in `file.thumb`.
/// È un'ottimizzazione: se qualcosa va storto il file resta senza anteprima.
pub async fn attach(api: &Api, room_id: &str, file: &mut ChatFile, bytes: &[u8]) {
    if !wanted(file, bytes) {
        return;
    }
    let Some((mime, data)) = shrink(bytes).await else {
        return;
    };
    // Un'anteprima che non risparmia almeno metà del peso non vale una richiesta in più.
    if data.len() * 2 > bytes.len() {
        return;
    }
    let ext = if mime == "image/webp" { "webp" } else { "jpg" };
    let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    let path = if dir.is_empty() {
        format!("{THUMBS_DIR}/{name}.{ext}")
    } else {
        format!("{dir}/{THUMBS_DIR}/{name}.{ext}")
    };
    if api
        .upload_file(room_id, &path, Some(mime), data)
        .await
        .is_ok()
    {
        file.thumb = Some(path);
    }
}

const SQUARE_JS: &str = r##"
const b64 = await dioxus.recv();
const side = await dioxus.recv();
try {
  const bin = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const bmp = await createImageBitmap(new Blob([bin]));
  const s = Math.min(bmp.width, bmp.height);
  const c = document.createElement("canvas");
  c.width = side; c.height = side;
  const ctx = c.getContext("2d");
  ctx.fillStyle = "#fff";
  ctx.fillRect(0, 0, side, side);
  ctx.drawImage(bmp, (bmp.width - s) / 2, (bmp.height - s) / 2, s, s, 0, 0, side, side);
  if (bmp.close) bmp.close();
  const blob = await new Promise((r) => c.toBlob(r, "image/jpeg", 0.88));
  if (!blob) return "";
  const buf = new Uint8Array(await blob.arrayBuffer());
  let out = "";
  for (let i = 0; i < buf.length; i += 0x8000) out += String.fromCharCode.apply(null, buf.subarray(i, i + 0x8000));
  return blob.type + "," + btoa(out);
} catch (_) {
  return "";
}
"##;

/// Ritaglia al centro un quadrato e lo riduce a `side`×`side` (JPEG), per la foto
/// profilo. `None` se l'immagine non si decodifica.
pub async fn square(bytes: &[u8], side: u32) -> Option<(String, Vec<u8>)> {
    let ev = document::eval(SQUARE_JS);
    ev.send(B64.encode(bytes)).ok()?;
    ev.send(side).ok()?;
    let out: String = ev.join().await.ok()?;
    let (mime, data) = out.split_once(',')?;
    let data = B64.decode(data).ok()?;
    (!data.is_empty()).then(|| (mime.to_string(), data))
}
