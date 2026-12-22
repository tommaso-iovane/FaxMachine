//! Sessione del bot, richieste al homeserver e identità degli utenti.
use std::sync::atomic::Ordering;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Homeserver, now_secs};
use crate::error::{ApiError, ApiResult};

impl Homeserver {
    pub(super) async fn password_login(&self, user: &str, password: &str) -> ApiResult<String> {
        let res = self
            .http
            .post(format!("{}/_matrix/client/v3/login", self.base))
            .json(&json!({
                "type": "m.login.password",
                "identifier": { "type": "m.id.user", "user": user },
                "password": password,
                "initial_device_display_name": "fax-server",
            }))
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(ApiError::Upstream(format!(
                "login {user}: {}",
                res.text().await.unwrap_or_default()
            )));
        }
        let v: Value = res.json().await?;
        v["access_token"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| ApiError::Upstream("login senza access_token".into()))
    }

    pub async fn bot_login(&self) -> ApiResult<()> {
        let t = self
            .password_login(&self.bot_localpart, &self.bot_password)
            .await?;
        *self.token.write().await = Some(t);
        Ok(())
    }

    pub(super) async fn bot_token(&self) -> ApiResult<String> {
        if let Some(t) = self.token.read().await.clone() {
            return Ok(t);
        }
        self.bot_login().await?;
        Ok(self.token.read().await.clone().unwrap_or_default())
    }

    /// Richiesta client-server autenticata come bot, con re-login su 401.
    pub(super) async fn bot_request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<reqwest::Response> {
        for attempt in 0..2 {
            let mut req = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .bearer_auth(self.bot_token().await?);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req.send().await?;
            if res.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                *self.token.write().await = None;
                continue;
            }
            return Ok(res);
        }
        unreachable!()
    }

    pub(crate) async fn bot_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> ApiResult<Value> {
        let res = self.bot_request(method, path, body).await?;
        let status = res.status();
        if !status.is_success() {
            return Err(ApiError::Upstream(format!(
                "{path}: {status} {}",
                res.text().await.unwrap_or_default()
            )));
        }
        Ok(res.json().await?)
    }

    pub(crate) fn mark_synced(&self) {
        self.last_sync.store(now_secs(), Ordering::Relaxed);
    }

    /// Secondi dall'ultima sync riuscita del bot; `None` se non ce n'è ancora stata una.
    pub fn sync_age(&self) -> Option<u64> {
        match self.last_sync.load(Ordering::Relaxed) {
            0 => None,
            t => Some(now_secs().saturating_sub(t)),
        }
    }

    /// Valida un OpenID token emesso dall'homeserver e restituisce l'MXID.
    pub async fn openid_userinfo(&self, token: &str) -> ApiResult<String> {
        #[derive(Deserialize)]
        struct UserInfo {
            sub: String,
        }
        let res = self
            .http
            .get(format!(
                "{}/_matrix/federation/v1/openid/userinfo",
                self.base
            ))
            .query(&[("access_token", token)])
            .send()
            .await?;
        if !res.status().is_success() {
            return Err(ApiError::Unauthorized);
        }
        let info: UserInfo = res.json().await?;
        if !self.is_local(&info.sub) {
            return Err(ApiError::Forbidden);
        }
        Ok(info.sub)
    }
}
