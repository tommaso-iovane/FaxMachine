mod admin;
mod ai;
mod auth;
mod calls;
mod channels;
mod config;
mod error;
mod files;
mod gifs;
mod invites;
mod limits;
mod matrix;
mod preview;
#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{MatchedPath, Request, State},
    response::Response,
    routing::{get, post},
};
use serde_json::json;
use tower_http::{compression::CompressionLayer, cors::CorsLayer, trace::TraceLayer};
use tracing_subscriber::EnvFilter;

use crate::{config::Config, files::Storage, matrix::Homeserver};

pub struct AppState {
    pub cfg: Config,
    pub hs: Arc<Homeserver>,
    pub storage: Storage,
    /// Client HTTP per KLIPY, Puter e LiveKit (il timeout si imposta per richiesta). Le anteprime
    /// dei link hanno il loro, che non raggiunge la rete interna.
    pub http: reqwest::Client,
    pub calls: calls::Guard,
    pub revoked: auth::Revoked,
    pub limits: limits::Limits,
    pub usage: files::Usage,
}

pub type SharedState = Arc<AppState>;

/// Ripete `op` finché riesce, con attesa crescente (1 s, 2 s, 4 s… fino a 30 s).
async fn retry<T, E, F, Fut>(what: &str, mut op: F) -> T
where
    E: std::fmt::Display,
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let mut wait = Duration::from_secs(1);
    loop {
        match op().await {
            Ok(v) => return v,
            Err(e) => {
                tracing::warn!("{what} fallito: {e}; riprovo tra {} s", wait.as_secs());
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(30));
            }
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let cfg = Config::from_env()?;
    let hs = Arc::new(Homeserver::new(&cfg));
    // All'avvio della macchina Continuwuity e RustFS possono non essere ancora pronti:
    // si riprova invece di uscire, perché Docker non riavvia un container che muore nei
    // primi 10 secondi (la policy `restart` vale solo dopo un avvio riuscito).
    retry("login dell'account di servizio", || hs.bot_login()).await;
    tracing::info!("account di servizio {} autenticato", hs.bot_user_id);
    let storage = Storage::new(&cfg);
    retry("preparazione del bucket S3", || storage.ensure_bucket()).await;

    let bind = cfg.bind_addr.clone();
    let state: SharedState = Arc::new(AppState {
        cfg,
        hs,
        storage,
        http: reqwest::Client::new(),
        calls: Default::default(),
        revoked: Default::default(),
        limits: Default::default(),
        usage: Default::default(),
    });
    tokio::spawn(matrix::sync::run(state.clone()));
    tokio::spawn(calls::run_guard(state.clone()));

    let app = router(state);
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("fax-server in ascolto su {bind}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// Tutte le rotte del backend.
fn router(state: SharedState) -> Router {
    let api = Router::new()
        .route("/session", post(auth::create_session))
        .route("/users", get(admin::directory))
        .route(
            "/admin/users",
            get(admin::list_users).post(admin::create_user),
        )
        .route(
            "/admin/users/{user_id}/deactivate",
            post(admin::deactivate_user),
        )
        .route(
            "/admin/users/{user_id}/password",
            post(admin::reset_password),
        )
        .route("/admin/users/{user_id}/admin", post(admin::set_admin))
        .route("/link-preview", get(preview::link_preview))
        .route("/gifs", get(gifs::search))
        .route("/ai/image", post(ai::generate_image))
        .route("/ai/ask", post(ai::ask))
        .route("/ai/speech", post(ai::speech))
        .route(
            "/rooms/{room_id}/files",
            get(files::list).delete(files::delete),
        )
        .route("/rooms/{room_id}/files/upload-url", post(files::upload_url))
        .route(
            "/rooms/{room_id}/files/multipart",
            post(files::multipart_start),
        )
        .route(
            "/rooms/{room_id}/files/multipart/part-urls",
            post(files::multipart_part_urls),
        )
        .route(
            "/rooms/{room_id}/files/multipart/complete",
            post(files::multipart_complete),
        )
        .route(
            "/rooms/{room_id}/files/multipart/abort",
            post(files::multipart_abort),
        )
        .route(
            "/rooms/{room_id}/files/download-url",
            get(files::download_url),
        )
        .route("/rooms/{room_id}/folders", post(files::create_folder))
        .route("/rooms/{room_id}/files/rename", post(files::rename))
        .route("/rooms/{room_id}/call-token", post(calls::call_token))
        .route("/rooms/{room_id}/call/mute", post(calls::mute_participant))
        .route("/rooms/{room_id}/invites", post(invites::create))
        .route("/rooms/{room_id}/channels", post(channels::create))
        .route("/invites/{token}", get(invites::info))
        .route("/invites/{token}/accept", post(invites::accept))
        .route(
            "/rooms/{room_id}/call-participants",
            get(calls::call_participants),
        );

    Router::new()
        .nest("/api", api)
        // Risposte JSON compresse (elenchi file, rubrica): meno byte su reti lente.
        .layer(CompressionLayer::new())
        .layer(CorsLayer::very_permissive())
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request| {
                    // Il modello della rotta, non il percorso: `/invites/{token}` contiene un
                    // segreto, e gli id delle stanze nei log non servono.
                    let route = req.extensions().get::<MatchedPath>();
                    tracing::info_span!(
                        "http",
                        method = %req.method(),
                        route = route.map_or("(nessuna)", |r| r.as_str()),
                    )
                })
                .on_response(|res: &Response, took: Duration, _: &tracing::Span| {
                    tracing::info!(status = res.status().as_u16(), ms = took.as_millis() as u64);
                })
                .on_request(())
                .on_failure(()),
        )
        // Fuori dal log: i controlli periodici lo riempirebbero.
        .route("/health", get(health))
        .with_state(state)
}

/// Il processo è vivo (sempre 200: se è giù il homeserver, riavviare il backend non serve).
/// `bot_ok` dice se il bot riceve gli eventi: la sync ritorna almeno ogni 30 s.
async fn health(State(st): State<SharedState>) -> Json<serde_json::Value> {
    let age = st.hs.sync_age();
    Json(json!({
        "status": "ok",
        "bot_ok": age.is_some_and(|a| a < 90),
        "bot_sync_age_secs": age,
    }))
}

/// Attende Ctrl+C o, in Docker, il SIGTERM di `docker stop`.
async fn shutdown() {
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term => {}
    }
    tracing::info!("arresto");
}
