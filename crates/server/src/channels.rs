//! Canali delle stanze (come su Discord): ogni canale è una stanza Matrix figlia.
use axum::{
    Json,
    extract::{Path, State},
};
use shared::{ChannelCreated, CreateChannelRequest, MODERATOR_POWER};

use crate::{
    SharedState,
    auth::AuthUser,
    error::{ApiError, ApiResult},
    files::detached,
};

/// Lunghezza massima del nome di un canale, in caratteri.
const MAX_NAME: usize = 80;

/// `POST /rooms/{room_id}/channels`: un moderatore (o proprietario) crea un canale.
pub async fn create(
    State(st): State<SharedState>,
    user: AuthUser,
    Path(room_id): Path<String>,
    Json(req): Json<CreateChannelRequest>,
) -> ApiResult<Json<ChannelCreated>> {
    user.require_member(&st, &room_id).await?;
    if st.hs.room_power(&room_id).await?.level(&user.user_id) < MODERATOR_POWER {
        return Err(ApiError::Forbidden);
    }
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(ApiError::BadRequest(format!(
            "il nome del canale deve avere da 1 a {MAX_NAME} caratteri"
        )));
    }
    let name = name.to_string();
    let room_id = detached(async move { st.hs.create_channel(&room_id, &name).await }).await?;
    Ok(Json(ChannelCreated { room_id }))
}
