//! Effetti della webcam per le chiamate native: sfondo sfocato o immagine di sfondo.
//!
//! Stesso modello della versione web (`assets/effects.js`): il «selfie segmenter» di
//! MediaPipe, eseguito in Rust con `tract`. `tract` non conosce l'ultimo operatore del
//! modello (`Convolution2DTransposeBias`, custom di MediaPipe), quindi si toglie dal grafo
//! modificando il flatbuffer in memoria e lo si calcola a mano insieme alla sigmoide finale.
//!
//! Ogni fotogramma (I420):
//!   1. rimpicciolito a 256×256 → maschera della persona (0 = sfondo, 255 = persona);
//!   2. la maschera si ingrandisce alla misura del fotogramma (libyuv, bilineare);
//!   3. sfondo = il fotogramma molto rimpicciolito e riingrandito (sfocato), oppure
//!      l'immagine scelta ritagliata come `object-fit: cover`;
//!   4. composizione piano per piano: `sfondo + (fotogramma − sfondo) · maschera`.

use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, ensure};
use livekit::webrtc::{
    native::yuv_helper,
    prelude::{I420Buffer, VideoBuffer, VideoFormatType},
    video_frame::native::VideoFrameBufferExt,
};
use tract_tflite::prelude::*;
use tract_tflite::tflite;

/// Modello incluso nell'app (lo stesso servito alla versione web).
const MODEL: &[u8] = include_bytes!("../../assets/vendor/mediapipe/selfie_segmenter.tflite");
/// Lato dell'ingresso del modello.
const SEG: usize = 256;
/// Lato dell'uscita del penultimo strato (16 canali), raddoppiato dalla convoluzione trasposta.
const FEAT: usize = SEG / 2;
const CH: usize = 16;

#[derive(Clone, Debug, Default, PartialEq)]
enum Effect {
    #[default]
    None,
    Blur,
    /// Data URL (JPEG) dell'immagine di sfondo.
    Image(String),
}

/// Effetto scelto, condiviso con i thread delle camere. `GEN` cambia a ogni modifica.
static CURRENT: Mutex<Effect> = Mutex::new(Effect::None);
static GEN: AtomicU64 = AtomicU64::new(0);

/// Imposta l'effetto dalle preferenze di `call.js` (`bgEffect`, `bgImage`).
pub fn set(effect: &str, image: &str) {
    let next = match effect {
        "blur" => Effect::Blur,
        "image" if !image.is_empty() => Effect::Image(image.to_string()),
        _ => Effect::None,
    };
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if *cur != next {
        *cur = next;
        GEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Il modello pronto all'uso, caricato una volta sola al primo effetto.
struct Model {
    plan: std::sync::Arc<TypedRunnableModel>,
    /// Pesi della convoluzione trasposta: `[ky][kx][canale]`.
    kernel: [f32; 4 * CH],
    bias: f32,
}

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| match load() {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!("effetti webcam: modello non caricato: {e:#}");
            None
        }
    })
    .as_ref()
}

fn load() -> anyhow::Result<Model> {
    let mut buf = MODEL.to_vec();
    let (ops_len_at, outputs_at, feat_tensor, kernel, bias) = {
        let m = tflite::root_as_model(&buf)?;
        let sg = m
            .subgraphs()
            .and_then(|s| s.iter().next())
            .context("nessun grafo")?;
        let ops = sg.operators().context("nessun operatore")?;
        let codes = m.operator_codes().context("nessun codice")?;
        let tensors = sg.tensors().context("nessun tensore")?;
        let buffers = m.buffers().context("nessun buffer")?;
        let idx = ops
            .iter()
            .position(|o| {
                codes.get(o.opcode_index() as usize).custom_code()
                    == Some("Convolution2DTransposeBias")
            })
            .context("convoluzione trasposta non trovata")?;
        // Dopo la convoluzione c'è solo la sigmoide: si tolgono entrambe.
        ensure!(idx + 2 == ops.len(), "struttura del modello inattesa");
        let ins: Vec<i32> = ops.get(idx).inputs().context("ingressi")?.iter().collect();
        ensure!(ins.len() == 3, "ingressi della convoluzione inattesi");
        // Pesi e bias arrivano da operatori DEQUANTIZE su costanti in float16.
        let read = |t: i32| -> anyhow::Result<Vec<f32>> {
            let prod = ops
                .iter()
                .find(|o| o.outputs().is_some_and(|out| out.iter().any(|x| x == t)))
                .context("costante non trovata")?;
            let src = prod.inputs().context("ingressi")?.get(0);
            let tensor = tensors.get(src as usize);
            ensure!(
                tensor.type_() == tflite::TensorType::FLOAT16,
                "tipo dei pesi inatteso"
            );
            let data = buffers
                .get(tensor.buffer() as usize)
                .data()
                .context("pesi vuoti")?
                .bytes();
            Ok(data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| f16_to_f32(u16::from_le_bytes(*c)))
                .collect())
        };
        let w = read(ins[1])?;
        let b = read(ins[2])?;
        ensure!(w.len() == 4 * CH && b.len() == 1, "forma dei pesi inattesa");
        let mut kernel = [0f32; 4 * CH];
        kernel.copy_from_slice(&w);
        // Posizioni nel buffer: la lunghezza del vettore degli operatori (4 byte prima
        // dei dati) e l'unico indice delle uscite del grafo.
        let base = buf.as_ptr() as usize;
        let ops_len_at = ops.bytes().as_ptr() as usize - base - 4;
        let outs = sg.outputs().context("uscite")?;
        ensure!(outs.len() == 1, "uscite inattese");
        let outputs_at = outs.bytes().as_ptr() as usize - base;
        (ops_len_at, outputs_at, ins[0], kernel, b[0])
    };
    let n = u32::from_le_bytes(buf[ops_len_at..ops_len_at + 4].try_into()?);
    buf[ops_len_at..ops_len_at + 4].copy_from_slice(&(n - 2).to_le_bytes());
    buf[outputs_at..outputs_at + 4].copy_from_slice(&feat_tensor.to_le_bytes());
    let plan = tract_tflite::tflite()
        .model_for_read(&mut &buf[..])?
        .into_optimized()?
        .into_runnable()?;
    Ok(Model { plan, kernel, bias })
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h >> 15 == 1 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let man = (h & 0x3ff) as f32;
    sign * match exp {
        0 => man * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + man / 1024.0) * 2f32.powi(exp - 15),
    }
}

/// Elaborazione per un thread della camera: tiene le risorse che dipendono dalla
/// misura del fotogramma e dall'effetto scelto.
#[derive(Default)]
pub struct Processor {
    /// Valore di `GEN` già letto (`None` = mai).
    seen: Option<u64>,
    effect: Effect,
    /// Immagine di sfondo già alla misura del fotogramma.
    image: Option<I420Buffer>,
    image_size: (u32, u32),
    /// Maschera precedente, per attenuare lo sfarfallio tra un fotogramma e l'altro.
    prev: Vec<u8>,
}

impl Processor {
    /// Vero se c'è un effetto da applicare (aggiorna la configurazione).
    pub fn active(&mut self) -> bool {
        let g = GEN.load(Ordering::Relaxed);
        if self.seen != Some(g) {
            self.seen = Some(g);
            let next = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if next != self.effect {
                self.effect = next;
                self.image = None;
                self.prev.clear();
            }
        }
        self.effect != Effect::None
    }

    /// Applica l'effetto al fotogramma. Se il modello non c'è lo lascia com'è.
    pub fn apply(&mut self, frame: &mut I420Buffer) {
        if !self.active() {
            return;
        }
        let Some(model) = model() else { return };
        let (w, h) = (frame.width(), frame.height());
        if w < 16 || h < 16 {
            return;
        }
        let Some(mask) = self.segment(model, frame) else {
            return;
        };
        if let Effect::Image(src) = &self.effect
            && (self.image.is_none() || self.image_size != (w, h))
        {
            self.image = decode_cover(src, w, h);
            self.image_size = (w, h);
            if self.image.is_none() {
                tracing::warn!("effetti webcam: immagine di sfondo non valida");
            }
        }
        let blurred;
        let background = match (&self.effect, &self.image) {
            (Effect::Image(_), Some(img)) => img,
            _ => {
                blurred = blur(frame);
                &blurred
            }
        };
        let mask_full = mask_buffer(&mask).scale(w as i32, h as i32);
        composite(frame, background, &mask_full);
    }

    /// Maschera della persona a 256×256 (0–255).
    fn segment(&mut self, model: &Model, frame: &mut I420Buffer) -> Option<Vec<u8>> {
        let small = frame.scale(SEG as i32, SEG as i32);
        let mut rgba = vec![0u8; SEG * SEG * 4];
        small.to_argb(
            VideoFormatType::ABGR,
            &mut rgba,
            (SEG * 4) as u32,
            SEG as i32,
            SEG as i32,
        );
        let input: Tensor =
            tract_ndarray::Array4::from_shape_fn((1, SEG, SEG, 3), |(_, y, x, c)| {
                rgba[(y * SEG + x) * 4 + c] as f32 / 255.0
            })
            .into();
        let out = match model.plan.run(tvec!(input.into())) {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!("effetti webcam: segmentazione: {e:#}");
                return None;
            }
        };
        let feat = out.first()?.to_plain_array_view::<f32>().ok()?;
        let feat = feat.as_slice()?;
        if feat.len() != FEAT * FEAT * CH {
            return None;
        }
        // Convoluzione trasposta 2×2 con passo 2 (16 → 1 canale) e sigmoide.
        let mut mask = vec![0u8; SEG * SEG];
        for y in 0..FEAT {
            for x in 0..FEAT {
                let f = &feat[(y * FEAT + x) * CH..][..CH];
                for k in 0..4 {
                    let wk = &model.kernel[k * CH..][..CH];
                    let s = model.bias + f.iter().zip(wk).map(|(a, b)| a * b).sum::<f32>();
                    let p = 1.0 / (1.0 + (-s).exp());
                    mask[(2 * y + k / 2) * SEG + 2 * x + k % 2] = (p * 255.0) as u8;
                }
            }
        }
        // Media con la maschera precedente: bordi meno ballerini, poco ritardo.
        if self.prev.len() == mask.len() {
            for (m, p) in mask.iter_mut().zip(&self.prev) {
                *m = ((*m as u16 * 2 + *p as u16) / 3) as u8;
            }
        }
        self.prev.clone_from(&mask);
        Some(mask)
    }
}

/// La maschera come I420 (Y piena, U e V a metà), così libyuv la ingrandisce per tutti e
/// tre i piani in un colpo solo.
fn mask_buffer(mask: &[u8]) -> I420Buffer {
    let mut buf = I420Buffer::new(SEG as u32, SEG as u32);
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data_mut();
    let half = SEG / 2;
    for r in 0..SEG {
        y[r * sy as usize..][..SEG].copy_from_slice(&mask[r * SEG..][..SEG]);
    }
    for r in 0..half {
        for c in 0..half {
            let a = |dy: usize, dx: usize| mask[(2 * r + dy) * SEG + 2 * c + dx] as u16;
            let m = ((a(0, 0) + a(0, 1) + a(1, 0) + a(1, 1)) / 4) as u8;
            u[r * su as usize + c] = m;
            v[r * sv as usize + c] = m;
        }
    }
    buf
}

/// Sfondo sfocato: il fotogramma ridotto a 1/16 (filtro a box di libyuv), ammorbidito e
/// riingrandito in bilineare.
fn blur(frame: &mut I420Buffer) -> I420Buffer {
    let (w, h) = (frame.width(), frame.height());
    let sw = ((w / 16).max(4) & !1) as i32;
    let sh = ((h / 16).max(4) & !1) as i32;
    let mut small = frame.scale(sw, sh);
    box_blur(&mut small);
    small.scale(w as i32, h as i32)
}

/// Sfocatura 3×3 sui tre piani di un buffer piccolo.
fn box_blur(buf: &mut I420Buffer) {
    let (w, h) = (buf.width() as usize, buf.height() as usize);
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data_mut();
    blur_plane(y, sy as usize, w, h);
    blur_plane(u, su as usize, w.div_ceil(2), h.div_ceil(2));
    blur_plane(v, sv as usize, w.div_ceil(2), h.div_ceil(2));
}

fn blur_plane(p: &mut [u8], stride: usize, w: usize, h: usize) {
    let src = p.to_vec();
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut n) = (0u32, 0u32);
            for yy in y.saturating_sub(1)..(y + 2).min(h) {
                for xx in x.saturating_sub(1)..(x + 2).min(w) {
                    sum += src[yy * stride + xx] as u32;
                    n += 1;
                }
            }
            p[y * stride + x] = (sum / n) as u8;
        }
    }
}

/// `frame = sfondo + (frame − sfondo) · maschera / 255`, su ciascun piano.
fn composite(frame: &mut I420Buffer, bg: &I420Buffer, mask: &I420Buffer) {
    let (w, h) = (frame.width() as usize, frame.height() as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (fs, bs, ms) = (frame.strides(), bg.strides(), mask.strides());
    let (by, bu, bv) = bg.data();
    let (my, mu, mv) = mask.data();
    let (fy, fu, fv) = frame.data_mut();
    blend(
        fy,
        fs.0 as usize,
        by,
        bs.0 as usize,
        my,
        ms.0 as usize,
        w,
        h,
    );
    blend(
        fu,
        fs.1 as usize,
        bu,
        bs.1 as usize,
        mu,
        ms.1 as usize,
        cw,
        ch,
    );
    blend(
        fv,
        fs.2 as usize,
        bv,
        bs.2 as usize,
        mv,
        ms.2 as usize,
        cw,
        ch,
    );
}

#[allow(clippy::too_many_arguments)]
fn blend(f: &mut [u8], fs: usize, b: &[u8], bs: usize, m: &[u8], ms: usize, w: usize, h: usize) {
    for y in 0..h {
        let fr = &mut f[y * fs..][..w];
        let br = &b[y * bs..][..w];
        let mr = &m[y * ms..][..w];
        for ((p, &bg), &a) in fr.iter_mut().zip(br).zip(mr) {
            let a = a as u32;
            *p = ((*p as u32 * a + bg as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
}

/// Decodifica il data URL dell'immagine di sfondo e la ritaglia/scala a `w×h` come
/// `object-fit: cover`.
fn decode_cover(src: &str, w: u32, h: u32) -> Option<I420Buffer> {
    use base64::Engine;
    let b64 = src.split_once(";base64,")?.1;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let mut dec =
        zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(&bytes[..]));
    dec.set_options(
        zune_jpeg::zune_core::options::DecoderOptions::default()
            .jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::RGBA),
    );
    let rgba = dec.decode().ok()?;
    let (iw, ih) = dec.dimensions()?;
    let (iw, ih) = (iw as u64, ih as u64);
    // Ritaglio centrale con le proporzioni del fotogramma.
    let (cw, ch) = if iw * h as u64 > ih * w as u64 {
        (ih * w as u64 / h as u64, ih)
    } else {
        (iw, iw * h as u64 / w as u64)
    };
    let (cw, ch) = ((cw as usize).max(2) & !1, (ch as usize).max(2) & !1);
    let (x0, y0) = ((iw as usize - cw) / 2, (ih as usize - ch) / 2);
    let mut crop = vec![0u8; cw * ch * 4];
    for r in 0..ch {
        let from = ((y0 + r) * iw as usize + x0) * 4;
        crop[r * cw * 4..][..cw * 4].copy_from_slice(rgba.get(from..from + cw * 4)?);
    }
    let mut buf = I420Buffer::new(cw as u32, ch as u32);
    {
        let (sy, su, sv) = buf.strides();
        let (y, u, v) = buf.data_mut();
        yuv_helper::abgr_to_i420(
            &crop,
            (cw * 4) as u32,
            y,
            sy,
            u,
            su,
            v,
            sv,
            cw as i32,
            ch as i32,
        );
    }
    Some(buf.scale(w as i32, h as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert!((f16_to_f32(0x3555) - 0.333).abs() < 0.001);
    }

    #[test]
    fn modello_si_carica() {
        let m = load().expect("modello");
        assert!(m.bias.is_finite());
        let input = Tensor::zero::<f32>(&[1, SEG, SEG, 3]).unwrap();
        let out = m.plan.run(tvec!(input.into())).unwrap();
        assert_eq!(out[0].shape(), &[1, FEAT, FEAT, CH]);
    }
}
