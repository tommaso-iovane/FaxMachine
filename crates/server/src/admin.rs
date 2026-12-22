//! Gestione account: nessuna registrazione libera, solo gli admin creano utenti.
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use shared::{CreateUserRequest, ResetPasswordRequest, SetAdminRequest, UserSummary};

use crate::{
    SharedState,
    auth::{Admin, AuthUser},
    error::{ApiError, ApiResult, detached},
};

pub async fn list_users(
    State(st): State<SharedState>,
    _: Admin,
) -> ApiResult<Json<Vec<UserSummary>>> {
    Ok(Json(st.hs.list_users(true).await?))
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
        .list_users(false)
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
    Admin(user): Admin,
    Json(req): Json<CreateUserRequest>,
) -> ApiResult<(StatusCode, Json<UserSummary>)> {
    let localpart = req.username.trim().to_lowercase();
    if !valid_localpart(&localpart) {
        return Err(ApiError::BadRequest(
            "username non valido (a-z 0-9 . _ - = /)".into(),
        ));
    }
    check_password(&req.password)?;
    // Niente controllo preventivo sul profilo: Continuwuity risponde 200 anche per gli
    // utenti inesistenti. Se il nome è preso lo dice `users create` (vedi create_user).
    let user_id = st.hs.user_id(&localpart);
    let (hs, r) = (st.hs.clone(), req.clone());
    detached(async move {
        hs.create_user(&localpart, &r.password, r.displayname.as_deref(), r.admin)
            .await
    })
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
    Admin(user): Admin,
    Path(user_id): Path<String>,
) -> ApiResult<StatusCode> {
    check_target(&st, &user_id)?;
    if user_id == user.user_id {
        return Err(ApiError::BadRequest(
            "non puoi disattivare te stesso".into(),
        ));
    }
    let (task, target) = (st.clone(), user_id.clone());
    detached(async move {
        let res = task.hs.deactivate_user(&target).await;
        // Anche se la risposta non è arrivata: il comando può essere andato a buon fine.
        task.revoked.revoke(&target);
        res
    })
    .await?;
    tracing::info!(admin = %user.user_id, target = %user_id, "utente disattivato");
    Ok(StatusCode::NO_CONTENT)
}

/// Le password passano in un comando `!admin`: niente spazi, e almeno 10 caratteri.
fn check_password(password: &str) -> ApiResult<()> {
    if password.chars().any(char::is_whitespace) {
        return Err(ApiError::BadRequest(
            "la password non può contenere spazi".into(),
        ));
    }
    if password.starts_with('-') {
        // Il parser dei comandi la leggerebbe come un'opzione.
        return Err(ApiError::BadRequest(
            "la password non può iniziare con un trattino".into(),
        ));
    }
    if password.chars().count() < 10 {
        return Err(ApiError::BadRequest(
            "la password deve avere almeno 10 caratteri".into(),
        ));
    }
    Ok(())
}

/// Solo utenti locali e mai l'account di servizio del backend.
fn check_target(st: &SharedState, user_id: &str) -> ApiResult<()> {
    if user_id == st.hs.bot_user_id {
        return Err(ApiError::BadRequest(
            "l'account di servizio non si modifica da qui".into(),
        ));
    }
    let local = user_id
        .strip_prefix('@')
        .and_then(|u| u.split_once(':'))
        .is_some_and(|(lp, server)| valid_localpart(lp) && server == st.cfg.server_name);
    if !local {
        return Err(ApiError::BadRequest("utente non valido".into()));
    }
    Ok(())
}

pub async fn reset_password(
    State(st): State<SharedState>,
    Admin(user): Admin,
    Path(user_id): Path<String>,
    Json(req): Json<ResetPasswordRequest>,
) -> ApiResult<StatusCode> {
    check_target(&st, &user_id)?;
    check_password(&req.password)?;
    let (task, target, logout) = (st.clone(), user_id.clone(), req.logout);
    detached(async move {
        let res = task.hs.reset_password(&target, &req.password, logout).await;
        // Chi è ancora collegato al homeserver ne ottiene subito un'altra.
        task.revoked.revoke(&target);
        res
    })
    .await?;
    tracing::info!(admin = %user.user_id, target = %user_id, logout, "password reimpostata");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_admin(
    State(st): State<SharedState>,
    Admin(user): Admin,
    Path(user_id): Path<String>,
    Json(req): Json<SetAdminRequest>,
) -> ApiResult<StatusCode> {
    check_target(&st, &user_id)?;
    if user_id == user.user_id && !req.admin {
        return Err(ApiError::BadRequest(
            "non puoi revocare il ruolo di admin a te stesso".into(),
        ));
    }
    let (hs, target) = (st.hs.clone(), user_id.clone());
    detached(async move { hs.set_admin(&target, req.admin).await }).await?;
    tracing::info!(admin = %user.user_id, target = %user_id, value = req.admin, "ruolo admin cambiato");
    Ok(StatusCode::NO_CONTENT)
}
