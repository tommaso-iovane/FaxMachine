//! Ricerca di GIF su KLIPY. Il backend fa da proxy, così la chiave API (`KLIPY_API_KEY`)
//! resta sul server; senza chiave la funzione è spenta (vedi `SessionResponse::gifs`).
use std::{
    hash::{Hash, Hasher},
    time::Duration,
};

use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;
use serde_json::Value;
use shared::{Gif, GifPage};

use crate::{
    SharedState,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    limits::Kind,
};

const PAGE: u32 = 24;
const TIMEOUT: Duration = Duration::from_secs(8);
/// Limite di pagine che chiediamo a KLIPY (24 × 200 GIF bastano e avanzano).
const MAX_PAGE: u32 = 200;

#[derive(Deserialize)]
pub struct GifQuery {
    #[serde(default)]
    q: String,
    /// Pagina richiesta, da 1.
    #[serde(default)]
    page: u32,
}

/// Identificativo stabile e anonimo dell'utente per KLIPY: un hash dell'ID Matrix salato
/// col segreto del server, così a KLIPY non arriva l'ID vero.
fn customer_id(secret: &str, user_id: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    secret.hash(&mut h);
    user_id.hash(&mut h);
    format!("{:016x}", h.finish())
}

pub async fn search(
    State(st): State<SharedState>,
    user: AuthUser,
    Query(q): Query<GifQuery>,
) -> ApiResult<Json<GifPage>> {
    let key = st
        .cfg
        .klipy_api_key
        .as_deref()
        .ok_or_else(|| ApiError::BadRequest("GIF non configurate sul server".into()))?;
    let term = q.q.trim();
    if term.chars().count() > 100 {
        return Err(ApiError::BadRequest("ricerca troppo lunga".into()));
    }
    st.limits.hit(Kind::Outgoing, &user.user_id)?;
    let page = q.page.clamp(1, MAX_PAGE).to_string();
    let per_page = PAGE.to_string();
    let customer = customer_id(&st.cfg.jwt_secret, &user.user_id);
    let mut params = vec![
        ("page", page.as_str()),
        ("per_page", per_page.as_str()),
        ("customer_id", customer.as_str()),
        ("locale", "it"),
        ("content_filter", "off"),
        ("format_filter", "gif,webp"),
    ];
    let endpoint = if term.is_empty() {
        "trending"
    } else {
        params.push(("q", term));
        "search"
    };
    let res = st
        .http
        .get(format!(
            "{}/api/v1/{key}/gifs/{endpoint}",
            st.cfg.klipy_api_url
        ))
        .query(&params)
        .timeout(TIMEOUT)
        .send()
        .await
        // L'URL della richiesta contiene la chiave: non deve finire nell'errore.
        .map_err(|e| ApiError::Upstream(format!("KLIPY: {}", e.without_url())))?;
    if !res.status().is_success() {
        return Err(ApiError::Upstream(format!("KLIPY: {}", res.status())));
    }
    let v: Value = res
        .json()
        .await
        .map_err(|e| ApiError::Upstream(format!("KLIPY: {}", e.without_url())))?;
    Ok(Json(parse(&v)))
}

fn dim(v: &Value) -> u32 {
    v.as_u64()
        .map(|n| n as u32)
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

/// `https` su KLIPY: il client carica l'indirizzo così com'è, e un altro host vedrebbe l'IP
/// di chi guarda.
fn klipy_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str()
                .is_some_and(|h| h == "klipy.com" || h.ends_with(".klipy.com"))
    })
}

/// Versione di una GIF KLIPY in una taglia (`hd`, `md`, `sm`, `xs`): WebP se c'è (più
/// leggera), altrimenti GIF.
fn rendition(file: &Value, size: &str) -> Option<(String, u32, u32)> {
    let s = &file[size];
    ["webp", "gif"].iter().find_map(|fmt| {
        let r = &s[*fmt];
        let url = r["url"].as_str()?;
        klipy_url(url).then(|| (url.to_string(), dim(&r["width"]), dim(&r["height"])))
    })
}

fn parse(v: &Value) -> GifPage {
    let data = &v["data"];
    let gifs: Vec<Gif> = data["data"]
        .as_array()
        .map(|a| {
            a.iter()
                // Nei risultati possono esserci annunci (`type: "ad"`): si tengono solo le GIF.
                .filter(|g| g["type"].as_str().is_none_or(|t| t == "gif"))
                .filter_map(|g| {
                    let file = &g["file"];
                    let (url, width, height) =
                        rendition(file, "md").or_else(|| rendition(file, "hd"))?;
                    let (preview, preview_width, preview_height) =
                        rendition(file, "sm").unwrap_or_else(|| (url.clone(), width, height));
                    let id = g["slug"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| g["id"].as_u64().map(|n| n.to_string()))
                        .or_else(|| g["id"].as_str().map(str::to_string))?;
                    Some(Gif {
                        id,
                        title: g["title"].as_str().unwrap_or_default().trim().to_string(),
                        url,
                        width,
                        height,
                        preview,
                        preview_width,
                        preview_height,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let current = data["current_page"].as_u64().unwrap_or(1) as u32;
    let has_next = data["has_next"].as_bool().unwrap_or(false);
    GifPage {
        next: (has_next && !gifs.is_empty() && current < MAX_PAGE).then_some(current + 1),
        gifs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn r(url: &str, w: u32) -> Value {
        json!({ "url": url, "width": w, "height": w, "size": 1000 })
    }

    #[test]
    fn solo_host_di_klipy() {
        assert!(klipy_url("https://static.klipy.com/a.gif"));
        for u in [
            "http://static.klipy.com/a",
            "https://klipy.com.evil.org/a",
            "https://evilklipy.com/a",
            "x",
        ] {
            assert!(!klipy_url(u), "{u}");
        }
    }

    #[test]
    fn legge_risposta_klipy() {
        let v = json!({
            "result": true,
            "data": {
                "data": [{
                    "id": 8041071659142944u64, "slug": "hello-hi-662", "title": "Hello ", "type": "gif",
                    "file": {
                        "md": { "gif": r("https://static.klipy.com/a.gif", 498), "webp": r("https://static.klipy.com/a.webp", 498) },
                        "sm": { "gif": r("https://static.klipy.com/b.gif", 220) }
                    }
                },
                { "id": 1, "slug": "annuncio", "type": "ad", "file": { "md": { "gif": r("https://x/ad.gif", 10) } } },
                { "id": 2, "slug": "senza-file", "type": "gif", "file": {} }],
                "current_page": 1, "per_page": 24, "has_next": true
            }
        });
        let p = parse(&v);
        assert_eq!(p.gifs.len(), 1);
        let g = &p.gifs[0];
        assert_eq!(g.id, "hello-hi-662");
        assert_eq!(g.title, "Hello");
        assert_eq!(g.url, "https://static.klipy.com/a.webp");
        assert_eq!((g.width, g.height), (498, 498));
        assert_eq!(g.preview, "https://static.klipy.com/b.gif");
        assert_eq!(p.next, Some(2));
    }

    #[test]
    fn ultima_pagina() {
        let v =
            json!({ "result": true, "data": { "data": [], "current_page": 3, "has_next": false } });
        assert_eq!(parse(&v).next, None);
    }

    #[test]
    fn customer_id_stabile_e_diverso() {
        assert_eq!(customer_id("s", "@a:x"), customer_id("s", "@a:x"));
        assert_ne!(customer_id("s", "@a:x"), customer_id("s", "@b:x"));
    }
}
