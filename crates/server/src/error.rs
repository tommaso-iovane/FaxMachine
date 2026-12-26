use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("non autenticato")]
    Unauthorized,
    #[error("accesso negato")]
    Forbidden,
    #[error("richiesta non valida: {0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("troppe richieste: riprova tra poco")]
    TooMany,
    /// Un servizio esterno ha fallito, con un motivo da mostrare all'utente.
    #[error("{0}")]
    Service(String),
    #[error("errore upstream: {0}")]
    Upstream(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        // Senza URL: può contenere token (`access_token` di `openid/userinfo`).
        ApiError::Upstream(e.without_url().to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self {
            ApiError::Unauthorized => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden => StatusCode::FORBIDDEN,
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::Conflict(_) => StatusCode::CONFLICT,
            ApiError::TooMany => StatusCode::TOO_MANY_REQUESTS,
            ApiError::Service(_) | ApiError::Upstream(_) => StatusCode::BAD_GATEWAY,
            ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        // I dettagli degli errori interni restano nei log.
        let msg = match &self {
            ApiError::Upstream(_) => {
                "un servizio del server non risponde come dovrebbe: riprova tra poco".to_string()
            }
            ApiError::Internal(_) => "errore interno del server".to_string(),
            e => e.to_string(),
        };
        if status.is_server_error() {
            tracing::error!("{self:#}");
        }
        (status, Json(json!({ "error": msg }))).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

/// Esegue `fut` in un task a parte e ne attende l'esito: se il client si disconnette, il
/// lavoro prosegue fino in fondo invece di fermarsi a metà.
pub async fn detached<T: Send + 'static>(
    fut: impl Future<Output = ApiResult<T>> + Send + 'static,
) -> ApiResult<T> {
    tokio::spawn(fut)
        .await
        .map_err(|e| ApiError::Internal(e.into()))?
}
