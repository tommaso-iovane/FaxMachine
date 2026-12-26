//! Comandi AI della chat, con Puter: immagini, risposte e voce. Come per le GIF il backend fa
//! da proxy: il token (`PUTER_AUTH_TOKEN`) resta sul server e nella pagina non entra lo
//! script di terzi `puter.js`, che potrebbe leggere la sessione Matrix. Senza token la
//! funzione è spenta (vedi `SessionResponse::ai`).
//!
//! Le richieste sono quelle che fa l'SDK (`puter.ai.txt2img`, `chat` e `txt2speech`) a
//! `/drivers/call`.
use std::time::Duration;

use axum::{
    Json,
    extract::State,
    http::header::CONTENT_TYPE,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use shared::{AI_ASK_MAX, AI_IMAGE_MAX, AI_SPEECH_MAX, AiAnswer, AiRequest};

use crate::{
    SharedState,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    limits::Kind,
    preview,
};

/// Tempo massimo in tutto. Sotto i 60 s a cui si fermano i client nativi (`read_timeout`) e
/// molti reverse proxy.
const TIMEOUT: Duration = Duration::from_secs(50);
const MAX_BYTES: usize = 20 * 1024 * 1024;
/// Tetto alla lunghezza (e al costo) di una risposta.
const ANSWER_TOKENS: u32 = 2000;
const ASK_SYSTEM: &str = "Rispondi alla domanda di un utente in una chat di gruppo. Usa la \
    lingua della domanda, sii conciso e usa solo Markdown semplice, senza HTML.";

pub async fn generate_image(
    State(st): State<SharedState>,
    user: AuthUser,
    Json(req): Json<AiRequest>,
) -> ApiResult<Response> {
    let (token, prompt) = check(&st, &user, &req, AI_IMAGE_MAX, Kind::AiImage)?;
    let args = json!({ "prompt": prompt, "model": st.cfg.puter_image_model });
    let call = ("puter-image-generation", "ai-image", "generate");
    let (mime, bytes) = limited(media(&st, token, call, args, image_type)).await?;
    Ok(([(CONTENT_TYPE, mime)], bytes).into_response())
}

/// Legge un testo ad alta voce (MP3).
pub async fn speech(
    State(st): State<SharedState>,
    user: AuthUser,
    Json(req): Json<AiRequest>,
) -> ApiResult<Response> {
    let (token, text) = check(&st, &user, &req, AI_SPEECH_MAX, Kind::Ai)?;
    // Le voci di OpenAI parlano la lingua del testo; quelle di AWS Polly (predefinite) una sola.
    let args = json!({
        "text": text,
        "provider": "openai",
        "model": "gpt-4o-mini-tts",
        "voice": "alloy",
        "response_format": "mp3",
    });
    let call = ("puter-tts", "ai-tts", "synthesize");
    let (mime, bytes) = limited(media(&st, token, call, args, mp3_type)).await?;
    Ok(([(CONTENT_TYPE, mime)], bytes).into_response())
}

pub async fn ask(
    State(st): State<SharedState>,
    user: AuthUser,
    Json(req): Json<AiRequest>,
) -> ApiResult<Json<AiAnswer>> {
    let (token, prompt) = check(&st, &user, &req, AI_ASK_MAX, Kind::Ai)?;
    let mut args = json!({
        "messages": [
            { "role": "system", "content": ASK_SYSTEM },
            { "role": "user", "content": prompt },
        ],
        "max_tokens": ANSWER_TOKENS,
    });
    // Senza modello sceglie Puter.
    if let Some(m) = &st.cfg.puter_chat_model {
        args["model"] = json!(m);
    }
    let call = ("puter-chat-completion", "ai-chat", "complete");
    let body = limited(driver_call(&st, token, call, args)).await?;
    let v = result(&body)?;
    let text =
        answer_text(&v).ok_or_else(|| ApiError::Upstream("Puter: risposta senza testo".into()))?;
    Ok(Json(AiAnswer { text }))
}

/// Controlli comuni: funzione accesa, testo valido, limite di richieste.
fn check<'a>(
    st: &'a SharedState,
    user: &AuthUser,
    req: &'a AiRequest,
    max: usize,
    kind: Kind,
) -> ApiResult<(&'a str, &'a str)> {
    let token = st
        .cfg
        .puter_auth_token
        .as_deref()
        .ok_or_else(|| ApiError::BadRequest("comandi AI non configurati sul server".into()))?;
    let prompt = req.prompt.trim();
    if prompt.is_empty() {
        return Err(ApiError::BadRequest("testo mancante".into()));
    }
    if prompt.chars().count() > max {
        return Err(ApiError::BadRequest("testo troppo lungo".into()));
    }
    st.limits.hit(kind, &user.user_id)?;
    Ok((token, prompt))
}

async fn limited<T>(fut: impl Future<Output = ApiResult<T>>) -> ApiResult<T> {
    tokio::time::timeout(TIMEOUT, fut)
        .await
        .map_err(|_| ApiError::Service("Puter non ha finito in tempo: riprova".into()))?
}

/// Chiama un driver di Puter: `(interfaccia, driver, metodo)`. Restituisce il corpo di una
/// risposta HTTP riuscita (gli errori possono stare anche lì dentro: vedi [`result`]).
async fn driver_call(
    st: &SharedState,
    token: &str,
    (interface, driver, method): (&str, &str, &str),
    args: Value,
) -> ApiResult<Vec<u8>> {
    let res = st
        .http
        .post(format!("{}/drivers/call", st.cfg.puter_api_url))
        .bearer_auth(token)
        .json(&json!({
            "interface": interface, "driver": driver, "method": method, "args": args,
        }))
        .send()
        .await?;
    let status = res.status();
    let body = read_limited(res).await?;
    if !status.is_success() {
        let v = serde_json::from_slice(&body).unwrap_or_default();
        return Err(puter_error(status.as_u16(), &v));
    }
    Ok(body)
}

/// Il campo `result` di una risposta JSON, o tutta la risposta se non c'è.
fn result(body: &[u8]) -> ApiResult<Value> {
    let mut v = serde_json::from_slice::<Value>(body).unwrap_or_else(|_| {
        // Un indirizzo può arrivare anche come testo semplice.
        Value::String(String::from_utf8_lossy(body).trim().to_string())
    });
    if v["success"] == false {
        return Err(puter_error(200, &v));
    }
    Ok(match v.get_mut("result") {
        Some(r) => r.take(),
        None => v,
    })
}

/// Chiama un driver che produce un file. Arriva come byte, oppure in JSON come `data:` o
/// indirizzo temporaneo.
async fn media(
    st: &SharedState,
    token: &str,
    call: (&str, &str, &str),
    args: Value,
    kind: fn(&[u8]) -> Option<&'static str>,
) -> ApiResult<(&'static str, Vec<u8>)> {
    let body = driver_call(st, token, call, args).await?;
    if let Some(mime) = kind(&body) {
        return Ok((mime, body));
    }
    let v = result(&body)?;
    let src =
        media_src(&v).ok_or_else(|| ApiError::Upstream("Puter: risposta senza file".into()))?;
    let bytes = if let Some(data) = src.strip_prefix("data:") {
        data.split_once(";base64,")
            .and_then(|(_, b)| STANDARD.decode(b).ok())
            .ok_or_else(|| ApiError::Upstream("Puter: `data:` URL non valido".into()))?
    } else {
        let res = preview::get_public(&st.cfg, src, TIMEOUT)
            .await
            .map_err(|e| ApiError::Upstream(format!("Puter: file non scaricato: {e}")))?;
        read_limited(res).await?
    };
    let mime = kind(&bytes)
        .ok_or_else(|| ApiError::Upstream("Puter: il file non è del tipo atteso".into()))?;
    Ok((mime, bytes))
}

/// Testo della risposta: `message.content` è una stringa o un elenco di blocchi.
fn answer_text(v: &Value) -> Option<String> {
    let content = &v["message"]["content"];
    let text = match content.as_array() {
        Some(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        None => content.as_str()?.to_string(),
    };
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Indirizzo del file nel risultato (una stringa o un oggetto).
fn media_src(r: &Value) -> Option<&str> {
    r.as_str()
        .or_else(|| {
            ["asset_url", "url", "href"]
                .iter()
                .find_map(|k| r[*k].as_str())
        })
        .filter(|s| !s.is_empty())
}

/// Errore di Puter: il motivo arriva all'utente, il messaggio originale solo nei log (senza,
/// di un errore restava solo il codice). Un codice più preciso può stare in `errorCode`, con
/// `code` generico: è così per i testi rifiutati (`bad_request` + `moderation_flagged`).
fn puter_error(status: u16, v: &Value) -> ApiError {
    let codes: Vec<&str> = [&v["errorCode"], &v["error"]["code"], &v["code"]]
        .into_iter()
        .filter_map(Value::as_str)
        .collect();
    let message: String = [&v["error"]["message"], &v["message"], &v["error"]]
        .into_iter()
        .find_map(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(300)
        .collect();
    let code = codes.first().copied().unwrap_or("sconosciuto");
    tracing::warn!(status, code, message, "errore di Puter");
    let is = |c: &str| codes.contains(&c);
    if status == 402 || is("insufficient_funds") {
        ApiError::Conflict(
            "il credito di Puter del server è finito: avvisa un amministratore".into(),
        )
    } else if is("moderation_flagged") {
        ApiError::BadRequest("testo rifiutato dal filtro dei contenuti".into())
    } else if status == 401 || is("token_auth_failed") {
        ApiError::Service("Puter non accetta il token del server: avvisa un amministratore".into())
    } else if status == 429 || is("upstream_rate_limited") {
        ApiError::Service("Puter ha troppe richieste: riprova tra poco".into())
    } else if status == 504 || is("upstream_timeout") {
        ApiError::Service("Puter non ha finito in tempo: riprova".into())
    } else {
        ApiError::Service(format!(
            "Puter ha risposto con un errore ({status}, {code})"
        ))
    }
}

async fn read_limited(mut res: reqwest::Response) -> ApiResult<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(ApiError::Upstream("Puter: risposta troppo grande".into()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Formato dai primi byte: quello dichiarato non è affidabile.
fn image_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// MP3: etichetta ID3 o inizio di un frame.
fn mp3_type(b: &[u8]) -> Option<&'static str> {
    let frame = b.len() > 2 && b[0] == 0xff && b[1] & 0xe0 == 0xe0;
    (b.starts_with(b"ID3") || frame).then_some("audio/mpeg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indirizzo_nella_risposta() {
        for v in [
            json!({ "success": true, "result": "https://a/b" }),
            json!({ "result": { "url": "https://a/b" } }),
            json!("https://a/b"),
        ] {
            let r = result(v.to_string().as_bytes()).unwrap();
            assert_eq!(media_src(&r), Some("https://a/b"), "{v}");
        }
        assert_eq!(result(b"https://a/b").unwrap(), json!("https://a/b"));
        assert_eq!(media_src(&json!({})), None);
        assert!(result(br#"{"success":false}"#).is_err());
    }

    #[test]
    fn testo_della_risposta() {
        let t = |c: Value| answer_text(&json!({ "message": { "content": c } }));
        assert_eq!(t(json!(" ciao ")).as_deref(), Some("ciao"));
        let blocks = json!([{ "type": "thinking" }, { "type": "text", "text": "ciao" }]);
        assert_eq!(t(blocks).as_deref(), Some("ciao"));
        assert_eq!(t(json!("")), None);
        assert_eq!(t(Value::Null), None);
    }

    #[test]
    fn riconosce_gli_mp3() {
        assert!(mp3_type(b"ID3\x04").is_some() && mp3_type(b"\xff\xfb\x90").is_some());
        assert!(mp3_type(b"\xff\xd8\xff").is_none() && mp3_type(b"{}").is_none());
    }

    #[test]
    fn errori_leggibili() {
        let e = puter_error(200, &json!({ "error": { "code": "insufficient_funds" } }));
        assert!(matches!(e, ApiError::Conflict(_)));
        assert!(matches!(
            puter_error(402, &json!({})),
            ApiError::Conflict(_)
        ));
        let e = puter_error(
            400,
            &json!({ "code": "bad_request", "errorCode": "moderation_flagged" }),
        );
        assert!(matches!(e, ApiError::BadRequest(_)));
        // Forma vera di un token sbagliato: `error` è un testo.
        let v = json!({ "error": "Authentication failed", "code": "token_auth_failed" });
        assert!(puter_error(401, &v).to_string().contains("token"));
        let e = puter_error(
            502,
            &json!({ "code": "upstream_failed", "message": "segreto" }),
        );
        let e = e.to_string();
        assert!(e.contains("502, upstream_failed") && !e.contains("segreto"));
    }
}
