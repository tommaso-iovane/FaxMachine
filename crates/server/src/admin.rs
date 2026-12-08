//! Gestione account: nessuna registrazione libera, solo gli admin creano utenti.
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use shared::{CreateUserRequest, UserSummary};

use crate::{
    SharedState,
    auth::AuthUser,
    error::{ApiError, ApiResult},
};

pub async fn list_users(
    State(st): State<SharedState>,
    user: AuthUser,
) -> ApiResult<Json<Vec<UserSummary>>> {
    user.require_admin()?;
    Ok(Json(st.hs.list_users().await?))
}

/// Rubrica degli utenti del server, per avviare un messaggio diretto. Aperta a tutti gli
/// utenti autenticati: la directory di Continuwuity mostra solo chi condivide già una
/// stanza, quindi un utente nuovo non troverebbe nessuno.
pub async fn directory(
    State(st): State<SharedState>,
    _user: AuthUser,
) -> ApiResult<Json<Vec<UserSummary>>> {
    let users = st
        .hs
        .list_users()
        .await?
        .into_iter()
        // `@conduit` è l'utente interno del server; il ruolo admin non serve qui.
        .filter(|u| !u.user_id.starts_with("@conduit:"))
        .map(|u| UserSummary { admin: false, ..u })
        .collect();
    Ok(Json(users))
}

fn valid_localpart(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '_' | '-' | '=' | '/'))
}

pub async fn create_user(
    State(st): State<SharedState>,
    user: AuthUser,
    Json(req): Json<CreateUserRequest>,
) -> ApiResult<(StatusCode, Json<UserSummary>)> {
    user.require_admin()?;
    let localpart = req.username.trim().to_lowercase();
    if !valid_localpart(&localpart) {
        return Err(ApiError::BadRequest(
            "username non valido (a-z 0-9 . _ - = /)".into(),
        ));
    }
    if req.password.chars().any(char::is_whitespace) {
        return Err(ApiError::BadRequest(
            "la password non può contenere spazi".into(),
        ));
    }
    if req.password.len() < 10 {
        return Err(ApiError::BadRequest(
            "la password deve avere almeno 10 caratteri".into(),
        ));
    }
    // Niente controllo preventivo sul profilo: Continuwuity risponde 200 anche per gli
    // utenti inesistenti. Se il nome è preso lo dice `users create` (vedi create_user).
    let user_id = st.hs.user_id(&localpart);
    st.hs
        .create_user(
            &localpart,
            &req.password,
            req.displayname.as_deref(),
            req.admin,
        )
        .await?;
    tracing::info!(admin = %user.user_id, created = %user_id, "utente creato");
    Ok((
        StatusCode::CREATED,
        Json(UserSummary {
            user_id,
            displayname: req.displayname,
            admin: req.admin,
            deactivated: false,
        }),
    ))
}

pub async fn deactivate_user(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(user_id): Path<String>,
) -> ApiResult<StatusCode> {
    user.require_admin()?;
    if user_id == user.user_id {
        return Err(ApiError::BadRequest(
            "non puoi disattivare te stesso".into(),
        ));
    }
    st.hs.deactivate_user(&user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
