use anyhow::Context;

#[derive(Clone)]
pub struct Config {
    pub bind_addr: String,
    /// URL interno di Continuwuity, es. `http://continuwuity:8008`
    pub homeserver_url: String,
    /// server_name Matrix, es. `example.org`
    pub server_name: String,
    /// Account di servizio (deve essere admin del server: membro di `#admins`).
    pub bot_user: String,
    pub bot_password: String,
    /// Alias della admin room di Continuwuity (default `#admins:<server_name>`).
    pub admin_room_alias: String,
    /// Segreto HMAC per i JWT di sessione del backend.
    pub jwt_secret: String,

    pub s3_endpoint: String,
    /// Endpoint raggiungibile dai client, usato per firmare le URL presigned.
    pub s3_public_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_access_key: String,
    pub s3_secret_key: String,
    /// Origini ammesse dalla policy CORS del bucket (upload/download dal browser).
    pub s3_cors_origins: Vec<String>,

    /// URL websocket pubblico di LiveKit, es. `wss://rtc.example.org`
    pub livekit_url: String,
    /// URL HTTP dell'API server di LiveKit (Twirp), es. `http://livekit:7880`.
    /// Default: `LIVEKIT_URL` con `ws`→`http`.
    pub livekit_api_url: String,
    pub livekit_api_key: String,
    pub livekit_api_secret: String,

    /// Chiave API (app key) di KLIPY per le GIF in chat; senza, le GIF sono disattivate.
    pub klipy_api_key: Option<String>,
    /// Base dell'API di KLIPY (default `https://api.klipy.com`; cambiarla serve solo per i test).
    pub klipy_api_url: String,

    /// Token di Puter per i comandi AI della chat; senza, sono disattivati.
    pub puter_auth_token: Option<String>,
    /// Base dell'API di Puter (default `https://api.puter.com`; cambiarla serve solo per i test).
    pub puter_api_url: String,
    /// Modello di Puter per le immagini.
    pub puter_image_model: String,
    /// Modello di Puter per `/ask` (`None` = il predefinito di Puter).
    pub puter_chat_model: Option<String>,

    /// Dimensione massima di un file caricato (`MAX_FILE_MB`), 0 = nessun limite.
    pub max_file_bytes: u64,
    /// Spazio massimo dei file di una stanza (`ROOM_QUOTA_MB`), 0 = nessun limite.
    pub room_quota_bytes: u64,
}

fn var(name: &str) -> anyhow::Result<String> {
    std::env::var(name).with_context(|| format!("variabile d'ambiente {name} mancante"))
}

/// Lunghezza minima dei segreti che firmano i token (HMAC-SHA256).
const MIN_SECRET: usize = 32;

/// Valore in MiB di una variabile facoltativa, convertito in byte.
fn megabytes(name: &str, default: u64) -> anyhow::Result<u64> {
    let mb = match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => v
            .trim()
            .parse()
            .with_context(|| format!("{name} deve essere un numero intero di MiB"))?,
        _ => default,
    };
    Ok(mb << 20)
}

fn check_secret(name: &str, value: String) -> anyhow::Result<String> {
    anyhow::ensure!(
        value.len() >= MIN_SECRET,
        "{name} è troppo corto: servono almeno {MIN_SECRET} caratteri (`openssl rand -hex 32`)"
    );
    Ok(value)
}

fn secret(name: &str) -> anyhow::Result<String> {
    check_secret(name, var(name)?)
}

fn var_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

/// Variabile facoltativa: vuota (come la passa il compose) vale come assente.
fn optional(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let s3_endpoint = var("S3_ENDPOINT")?;
        let server_name = var("MATRIX_SERVER_NAME")?;
        Ok(Self {
            bind_addr: var_or("BIND_ADDR", "0.0.0.0:8080"),
            homeserver_url: var("HOMESERVER_URL")?.trim_end_matches('/').to_string(),
            admin_room_alias: var_or("ADMIN_ROOM_ALIAS", &format!("#admins:{server_name}")),
            server_name,
            bot_user: var_or("BOT_USER", "fax-bot"),
            bot_password: var("BOT_PASSWORD")?,
            jwt_secret: secret("JWT_SECRET")?,
            s3_public_endpoint: var_or("S3_PUBLIC_ENDPOINT", &s3_endpoint),
            s3_endpoint,
            s3_region: var_or("S3_REGION", "us-east-1"),
            s3_bucket: var("S3_BUCKET")?,
            s3_access_key: var("S3_ACCESS_KEY")?,
            s3_secret_key: var("S3_SECRET_KEY")?,
            s3_cors_origins: var_or("S3_CORS_ORIGINS", "*")
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            livekit_api_url: std::env::var("LIVEKIT_API_URL")
                .unwrap_or_else(|_| {
                    std::env::var("LIVEKIT_URL")
                        .unwrap_or_default()
                        .replacen("ws", "http", 1)
                })
                .trim_end_matches('/')
                .to_string(),
            livekit_url: var("LIVEKIT_URL")?,
            livekit_api_key: var("LIVEKIT_API_KEY")?,
            livekit_api_secret: secret("LIVEKIT_API_SECRET")?,
            klipy_api_key: optional("KLIPY_API_KEY"),
            klipy_api_url: var_or("KLIPY_API_URL", "https://api.klipy.com")
                .trim_end_matches('/')
                .to_string(),
            puter_auth_token: optional("PUTER_AUTH_TOKEN"),
            puter_api_url: var_or("PUTER_API_URL", "https://api.puter.com")
                .trim_end_matches('/')
                .to_string(),
            puter_chat_model: optional("PUTER_CHAT_MODEL"),
            puter_image_model: optional("PUTER_IMAGE_MODEL")
                .unwrap_or_else(|| "stability-ai/stable-diffusion-3.5-medium".into()),
            max_file_bytes: megabytes("MAX_FILE_MB", 5 * 1024)?,
            room_quota_bytes: megabytes("ROOM_QUOTA_MB", 0)?,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn segreti_corti_rifiutati() {
        let err = super::check_secret("JWT_SECRET", "abc123".into()).unwrap_err();
        assert!(err.to_string().contains("JWT_SECRET") && !err.to_string().contains("abc123"));
        assert!(super::check_secret("X", "a".repeat(32)).is_ok());
    }
}
