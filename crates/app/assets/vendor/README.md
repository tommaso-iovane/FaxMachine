# Librerie JS incluse nell'app

| File | Origine | Licenza |
|---|---|---|
| `livekit-client-2.26.2.umd.js` | npm `livekit-client@2.26.2`, `dist/livekit-client.umd.js` (sha512 `SfY8Z/chzonpng1fyRxrzBOwJXeOMf2eDdlaTvKa8Bm8E35c8hPEzDCRT2YiUqQr1lWXPFiW3nWTlhrWWB2TjQ==`) | Apache-2.0 (`LICENSE-livekit-client`) |

Per aggiornare: `npm pack livekit-client@<versione>`, copiare `dist/livekit-client.umd.js`
con la versione nel nome e cambiare il percorso in `LIVEKIT_JS` (`src/main.rs`).
| `mediapipe/vision_bundle.mjs`, `mediapipe/wasm/vision_wasm_internal.{js,wasm}` | npm `@mediapipe/tasks-vision@0.10.14` (solo la variante SIMD) | Apache-2.0 (`mediapipe/LICENSE`) |
| `mediapipe/selfie_segmenter.tflite` | `storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter/float16/latest/` (sha256 `191ac9529ae506ee0beefa6b2c945a172dab9d07d1e802a290a4e4038226658b`) | Apache-2.0 |

La cartella `mediapipe/` serve agli effetti della webcam (`assets/effects.js`) e si scarica
solo quando l'utente attiva uno sfondo sfocato o un'immagine.
