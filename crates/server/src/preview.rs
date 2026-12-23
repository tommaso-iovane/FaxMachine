//! Anteprime dei link in chat: il backend scarica la pagina e ne legge i tag Open Graph.
//!
//! Il backend vive nella stessa rete di homeserver, S3 e LiveKit, quindi scaricare un URL
//! scelto da un utente è un rischio di SSRF: si accettano solo `http`/`https` e solo
//! indirizzi IP pubblici, controllati sia per gli IP scritti nell'URL sia per quelli
//! risolti dal DNS (anche a ogni redirect).
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{Query, State},
};
use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect,
};
use serde::Deserialize;
use shared::LinkPreview;

use crate::{
    SharedState,
    auth::AuthUser,
    config::Config,
    error::{ApiError, ApiResult},
    limits::Kind,
};

/// Byte massimi letti da una pagina. I tag Open Graph stanno nell'`<head>` e la lettura si
/// ferma alla sua chiusura, ma alcune pagine (es. YouTube) lo chiudono dopo ~900 KB.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);
const MAX_REDIRECTS: usize = 4;
/// Le anteprime restano in memoria per un'ora (anche quelle mancate).
const CACHE_TTL: Duration = Duration::from_secs(3600);
const CACHE_MAX: usize = 2000;
const MAX_TEXT: usize = 300;

type Cache = Mutex<HashMap<String, (Instant, Option<LinkPreview>)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// IP raggiungibile su Internet: niente loopback, reti private, link-local, CGNAT,
/// multicast e indirizzi riservati.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80 // link-local
                || (s[0] == 0x2001 && s[1] == 0x0db8) // documentazione
                || (s[0] == 0x64 && s[1] == 0xff9b) // NAT64
                || (s[0] & 0xffc0) == 0xfec0 // site-local
                // Formati che contengono un IPv4, anche privato: 6to4, Teredo, compatibili.
                || s[0] == 0x2002
                || (s[0] == 0x2001 && s[1] == 0)
                || s[..6] == [0; 6]
                || v6 == Ipv6Addr::UNSPECIFIED)
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // benchmark 198.18/15
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || o[0] >= 240)
}

/// Risolutore DNS che scarta gli indirizzi non pubblici: un nome che punta solo a reti
/// interne (es. `continuwuity` nella rete docker) non si raggiunge.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()) && !is_own(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(format!("{host}: nessun indirizzo pubblico").into());
            }
            let it: Addrs = Box::new(addrs.into_iter());
            Ok(it)
        })
    }
}

/// Indirizzi pubblici di questo server, da non raggiungere passando «da fuori»: quelli degli
/// host configurati (file e chiamate), risolti al massimo una volta ogni [`OWN_TTL`].
static OWN_IPS: Mutex<Option<(Instant, HashSet<IpAddr>)>> = Mutex::new(None);
const OWN_TTL: Duration = Duration::from_secs(300);

fn is_own(ip: IpAddr) -> bool {
    let g = OWN_IPS.lock().unwrap();
    g.as_ref().is_some_and(|(_, ips)| ips.contains(&ip))
}

async fn refresh_own_ips(cfg: &Config) {
    if let Some((at, _)) = &*OWN_IPS.lock().unwrap()
        && at.elapsed() < OWN_TTL
    {
        return;
    }
    let mut ips = HashSet::new();
    for url in [&cfg.s3_public_endpoint, &cfg.livekit_url] {
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(String::from));
        if let Some(h) = host
            && let Ok(addrs) = tokio::net::lookup_host((h.as_str(), 0)).await
        {
            ips.extend(addrs.map(|a| a.ip()));
        }
    }
    *OWN_IPS.lock().unwrap() = Some((Instant::now(), ips));
}

/// Immagine che il client può caricare: stesse regole delle pagine, nome compreso. Il client
/// la scarica da sé, quindi un indirizzo interno punterebbe alla rete di chi guarda.
async fn public_image(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else { return false };
    if !allowed(&u) {
        return false;
    }
    let Some(url::Host::Domain(d)) = u.host() else {
        return true;
    };
    match tokio::net::lookup_host((d, 0)).await {
        Ok(addrs) => {
            let ips: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            !ips.is_empty() && ips.into_iter().all(is_public)
        }
        Err(_) => false,
    }
}

/// URL ammesso: `http(s)` sulle porte standard e, se l'host è un IP scritto per esteso,
/// pubblico.
fn allowed(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    if !matches!(url.port(), None | Some(80 | 443)) {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => is_public(IpAddr::V4(ip)) && !is_own(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => is_public(IpAddr::V6(ip)) && !is_own(IpAddr::V6(ip)),
        Some(url::Host::Domain(d)) => !d.is_empty() && d != "localhost",
        None => false,
    }
}

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .dns_resolver(Arc::new(PublicOnly))
            .redirect(redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= MAX_REDIRECTS {
                    attempt.error("troppi redirect")
                } else if allowed(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .timeout(TIMEOUT)
            .user_agent("Mozilla/5.0 (compatible; FaxMachineBot/1.0; +link-preview)")
            .build()
            .expect("client HTTP delle anteprime")
    })
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    url: String,
}

pub async fn link_preview(
    State(st): State<SharedState>,
    user: AuthUser,
    Query(q): Query<PreviewQuery>,
) -> ApiResult<Json<Option<LinkPreview>>> {
    let url =
        Url::parse(q.url.trim()).map_err(|_| ApiError::BadRequest("URL non valido".into()))?;
    if !allowed(&url) {
        return Err(ApiError::BadRequest("URL non ammesso".into()));
    }
    let key = url.to_string();
    if let Some((at, hit)) = cache().lock().unwrap().get(&key)
        && at.elapsed() < CACHE_TTL
    {
        return Ok(Json(hit.clone()));
    }
    st.limits.hit(Kind::Outgoing, &user.user_id)?;
    refresh_own_ips(&st.cfg).await;
    if !allowed(&url) {
        return Err(ApiError::BadRequest("URL non ammesso".into()));
    }
    let mut preview = fetch(&url).await.unwrap_or_else(|e| {
        tracing::debug!(%url, "anteprima non disponibile: {e}");
        None
    });
    if let Some(p) = &mut preview
        && let Some(img) = &p.image
        && !public_image(img).await
    {
        p.image = None;
    }
    let mut c = cache().lock().unwrap();
    if c.len() >= CACHE_MAX {
        c.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
        if c.len() >= CACHE_MAX {
            c.clear();
        }
    }
    c.insert(key, (Instant::now(), preview.clone()));
    Ok(Json(preview))
}

/// Scarica un indirizzo ricevuto da un servizio esterno, con gli stessi controlli anti-SSRF
/// delle anteprime.
pub async fn get_public(
    cfg: &Config,
    url: &str,
    timeout: Duration,
) -> anyhow::Result<reqwest::Response> {
    let url = Url::parse(url)?;
    refresh_own_ips(cfg).await;
    anyhow::ensure!(allowed(&url), "indirizzo non ammesso");
    let res = client()
        .get(url)
        .timeout(timeout)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.without_url())?;
    Ok(res)
}

async fn fetch(url: &Url) -> anyhow::Result<Option<LinkPreview>> {
    let mut res = client()
        .get(url.clone())
        .header("Accept", "text/html,application/xhtml+xml,image/*;q=0.9")
        .header("Accept-Language", "it,en;q=0.8")
        .send()
        .await?
        .error_for_status()?;
    let final_url = res.url().clone();
    if !allowed(&final_url) {
        return Ok(None);
    }
    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Link diretto a un'immagine: il corpo non serve, la mostra il client.
    if let Some(p) = image_preview(&content_type, &final_url) {
        return Ok(Some(p));
    }
    if !content_type.contains("html") {
        return Ok(None);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        let from = body.len().saturating_sub(8);
        body.extend_from_slice(&chunk);
        let head_closed = body[from..]
            .windows(7)
            .any(|w| w.eq_ignore_ascii_case(b"</head>"));
        if head_closed || body.len() >= MAX_BYTES {
            break;
        }
    }
    let html = String::from_utf8_lossy(&body);
    Ok(parse(&html, &final_url))
}

/// Formati che i browser (e le webview dell'app) sanno mostrare in un `<img>`. Niente SVG:
/// può contenere script e riferimenti esterni.
const IMAGE_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/avif",
    "image/bmp",
];

/// Anteprima di un link che è direttamente un'immagine (dal `Content-Type` della risposta).
fn image_preview(content_type: &str, url: &Url) -> Option<LinkPreview> {
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    if !IMAGE_TYPES.contains(&mime) {
        return None;
    }
    let name = url
        .path_segments()
        .and_then(|mut s| s.next_back().map(str::to_string))
        .filter(|n| !n.is_empty());
    Some(LinkPreview {
        url: url.to_string(),
        site_name: url
            .host_str()
            .map(|h| h.trim_start_matches("www.").to_string()),
        title: name.map(|n| clip(&n)),
        description: None,
        image: Some(url.to_string()),
        is_image: true,
    })
}

/// Estrae titolo, descrizione, immagine e nome del sito dai tag `<meta>` e da `<title>`.
fn parse(html: &str, base: &Url) -> Option<LinkPreview> {
    let mut meta: HashMap<String, String> = HashMap::new();
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find("<meta") {
        let start = pos + i;
        let Some(end) = lower[start..].find('>') else {
            break;
        };
        let tag = &html[start..start + end];
        let attrs = attributes(tag);
        let key = attrs
            .get("property")
            .or_else(|| attrs.get("name"))
            .map(|k| k.to_ascii_lowercase());
        if let (Some(k), Some(v)) = (key, attrs.get("content"))
            && !v.trim().is_empty()
        {
            meta.entry(k).or_insert_with(|| v.trim().to_string());
        }
        pos = start + end;
    }
    let title_tag = lower.find("<title").and_then(|i| {
        let open = i + lower[i..].find('>')? + 1;
        let close = open + lower[open..].find("</title")?;
        Some(decode_entities(html[open..close].trim()))
    });
    let get = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| meta.get(*k))
            .map(|v| decode_entities(v))
            .filter(|v| !v.is_empty())
    };
    let title = get(&["og:title", "twitter:title"]).or(title_tag.filter(|t| !t.is_empty()));
    let description = get(&["og:description", "twitter:description", "description"]);
    let image = get(&[
        "og:image",
        "og:image:url",
        "og:image:secure_url",
        "twitter:image",
    ])
    .and_then(|i| base.join(&i).ok())
    .filter(|u| matches!(u.scheme(), "http" | "https"))
    .map(|u| u.to_string());
    let site_name = get(&["og:site_name", "application-name"]).or_else(|| {
        base.host_str()
            .map(|h| h.trim_start_matches("www.").to_string())
    });
    if title.is_none() && description.is_none() {
        return None;
    }
    Some(LinkPreview {
        url: base.to_string(),
        site_name: site_name.map(|s| clip(&s)),
        title: title.map(|s| clip(&s)),
        description: description.map(|s| clip(&s)),
        image,
        is_image: false,
    })
}

fn clip(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= MAX_TEXT {
        s
    } else {
        let mut out: String = s.chars().take(MAX_TEXT).collect();
        out.push('…');
        out
    }
}

/// Attributi di un tag (`<meta property="og:title" content="...">`), con le virgolette
/// doppie, singole o senza.
fn attributes(tag: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let b = tag.as_bytes();
    // Salta il nome del tag.
    let mut i = tag.find(char::is_whitespace).unwrap_or(tag.len());
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'/') {
            i += 1;
        }
        let ns = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'=' && b[i] != b'/' {
            i += 1;
        }
        let name = tag[ns..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                let q = b[i];
                i += 1;
                let vs = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                value = tag[vs..i].to_string();
                i += 1;
            } else {
                let vs = i;
                while i < b.len() && !b[i].is_ascii_whitespace() {
                    i += 1;
                }
                value = tag[vs..i].to_string();
            }
        }
        if !name.is_empty() {
            out.entry(name).or_insert(value);
        } else {
            i += 1;
            while !tag.is_char_boundary(i.min(b.len())) {
                i += 1;
            }
        }
    }
    out
}

/// Entità HTML più comuni, numeriche e con nome.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Sui byte: un taglio a 12 byte può cadere dentro un carattere. `;` è ASCII, quindi
        // l'indice trovato è sempre un confine valido.
        let Some(end) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn testo_non_ascii_senza_panic() {
        assert_eq!(
            decode_entities("Q&A：日本語のページ"),
            "Q&A：日本語のページ"
        );
        assert_eq!(decode_entities("a &amp; b&#233;"), "a & bé");
        attributes(r#"<meta ="a"é"#);
        attributes("<meta =é x=1");
        attributes("<meta é=\"è");
    }

    #[test]
    fn ipv6_che_nascondono_un_ipv4() {
        for ip in ["2002:7f00:1::", "2001:0:1::", "::7f00:1", "fec0::1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_public("2606:4700:4700::1111".parse().unwrap()));
        assert!(!allowed(&Url::parse("http://example.org:9000/").unwrap()));
        assert!(allowed(&Url::parse("https://example.org:443/").unwrap()));
    }

    #[test]
    fn ip_pubblici_e_privati() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.17.0.2",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} non è pubblico");
        }
        for ip in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip} è pubblico");
        }
    }

    #[test]
    fn link_a_immagini() {
        let u = Url::parse("https://example.org/foto/gatto.jpg?x=1").unwrap();
        let p = image_preview("image/jpeg", &u).unwrap();
        assert!(p.is_image);
        assert_eq!(
            p.image.as_deref(),
            Some("https://example.org/foto/gatto.jpg?x=1")
        );
        assert_eq!(p.title.as_deref(), Some("gatto.jpg"));
        assert!(
            image_preview(
                "IMAGE/PNG; charset=binary".to_ascii_lowercase().as_str(),
                &u
            )
            .is_some()
        );
        assert!(image_preview("image/svg+xml", &u).is_none());
        assert!(image_preview("text/html; charset=utf-8", &u).is_none());
    }

    #[tokio::test]
    async fn immagini_solo_pubbliche() {
        assert!(public_image("https://1.1.1.1/a.png").await);
        for u in [
            "http://192.168.1.1/a.png",
            "http://localhost/a",
            "https://1.1.1.1:8443/a",
            "data:image/png,x",
            "http://nome.invalid/a",
        ] {
            assert!(!public_image(u).await, "{u}");
        }
    }

    #[test]
    fn url_ammessi() {
        let ok = |s: &str| allowed(&Url::parse(s).unwrap());
        assert!(ok("https://example.org/a"));
        assert!(!ok("http://127.0.0.1:8008/_matrix"));
        assert!(!ok("http://[::1]/"));
        assert!(!ok("http://localhost/"));
        assert!(!ok("file:///etc/passwd"));
        assert!(!ok("ftp://example.org/"));
    }

    #[test]
    fn legge_open_graph() {
        let html = r#"<html><head><title>Titolo &amp; pagina</title>
            <meta property="og:title" content="Titolo OG">
            <meta name='description' content='Descrizione &quot;breve&quot;'>
            <meta content="/img/a.png" property="og:image" />
            </head></html>"#;
        let base = Url::parse("https://www.example.org/post/1").unwrap();
        let p = parse(html, &base).unwrap();
        assert_eq!(p.title.as_deref(), Some("Titolo OG"));
        assert_eq!(p.description.as_deref(), Some("Descrizione \"breve\""));
        assert_eq!(
            p.image.as_deref(),
            Some("https://www.example.org/img/a.png")
        );
        assert_eq!(p.site_name.as_deref(), Some("example.org"));

        let only_title = parse("<title>Solo titolo</title>", &base).unwrap();
        assert_eq!(only_title.title.as_deref(), Some("Solo titolo"));
        assert!(parse("<p>niente</p>", &base).is_none());
    }
}
