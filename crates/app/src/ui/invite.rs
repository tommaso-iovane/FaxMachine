//! Link d'invito alle stanze: creazione (scheda Membri) e apertura (dialogo globale).
//!
//! Il link è `<app>/?invite=<token>`: sul web si apre nel browser e l'app lo legge
//! all'avvio; nelle app native si incolla in «Nuova stanza → Hai un link d'invito?».
use dioxus::prelude::*;
use shared::{INVITE_TTLS, InviteInfo, InviteLink};

use crate::{
    matrix::Mx,
    store::{Store, View},
    ui::{CopyButton, format_day, format_ts, icons::Icon, short_name},
};

/// Etichetta di una durata del link.
fn ttl_label(ttl: u64) -> &'static str {
    match ttl {
        3600 => "1 ora",
        86_400 => "24 ore",
        604_800 => "1 settimana",
        _ => "1 mese",
    }
}

/// Token da un link incollato (`…?invite=<token>`) o dal token nudo.
pub fn token_from(text: &str) -> Option<String> {
    let text = text.trim();
    let raw = match text.split_once("invite=") {
        Some((_, rest)) => rest.split(['&', '#', ' ']).next().unwrap_or_default(),
        None => text,
    };
    let raw = urlencoding::decode(raw).map(|c| c.into_owned()).ok()?;
    // Un JWT: tre parti base64url separate da punti.
    let ok = raw.split('.').count() == 3
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ok.then_some(raw)
}

/// Indirizzo dell'app per il link: l'origine della pagina sul web, altrove l'homeserver
/// (in produzione è lo stesso host dell'app web).
async fn app_origin(store: Store) -> String {
    if cfg!(target_arch = "wasm32")
        && let Ok(v) = document::eval("return window.location.origin;").await
        && let Some(o) = v.as_str()
    {
        return o.to_string();
    }
    store
        .client()
        .homeserver()
        .to_string()
        .trim_end_matches('/')
        .to_string()
}

/// Sul web legge `?invite=` dall'indirizzo e lo toglie (resta in attesa fino all'accesso).
pub async fn read_from_location(mut store: Store) {
    if !cfg!(target_arch = "wasm32") {
        return;
    }
    let Ok(v) = document::eval(
        r#"const u = new URL(window.location.href);
const t = u.searchParams.get("invite");
if (t) { u.searchParams.delete("invite"); history.replaceState(null, "", u.toString()); }
return t || "";"#,
    )
    .await
    else {
        return;
    };
    if let Some(t) = v.as_str().and_then(token_from) {
        store.pending_invite.set(Some(t));
    }
}

/// Scheda «Link d'invito» nel pannello Membri.
#[component]
pub fn InviteLinkCard(room_id: String) -> Element {
    let store = use_context::<Store>();
    let mut ttl = use_signal(|| INVITE_TTLS[0]);
    let mut link = use_signal(|| None::<(String, InviteLink)>);
    let mut busy = use_signal(|| false);
    let rights = crate::ui::use_rights(room_id.clone());
    let create = move |_| {
        let rid = room_id.clone();
        busy.set(true);
        spawn(async move {
            if let Some(l) = store.report(store.api().create_invite(&rid, ttl()).await) {
                let url = format!("{}/?invite={}", app_origin(store).await, l.token);
                link.set(Some((url, l)));
            }
            busy.set(false);
        });
    };
    let expires = link().map(|(_, l)| {
        let ms = l.expires_at * 1000;
        format!("{} alle {}", format_day(ms).to_lowercase(), format_ts(ms))
    });
    if !rights.invite {
        return rsx! {};
    }
    rsx! {
        div { class: "card invite-card",
            div { class: "card-head",
                h3 { Icon { name: "link" } " Link d'invito" }
                p { class: "muted", "Chi ha un account e apre il link entra nella stanza. Il link smette di valere alla scadenza, se esci dalla stanza o se non puoi più invitare." }
            }
            div { class: "invite-row",
                label { class: "sr-only", r#for: "invite-ttl", "Scadenza" }
                select { id: "invite-ttl", class: "input",
                    onchange: move |e| {
                        if let Ok(v) = e.value().parse() { ttl.set(v); link.set(None); }
                    },
                    for t in INVITE_TTLS {
                        option { key: "{t}", value: "{t}", selected: t == ttl(), "Scade tra {ttl_label(t)}" }
                    }
                }
                button { r#type: "button", class: "btn primary", disabled: busy(), onclick: create,
                    if busy() { Icon { name: "loader", class: "spin" } } else { Icon { name: "link" } }
                    "Crea link"
                }
            }
            if let Some((url, _)) = link() {
                div { class: "input-with-btn",
                    input { class: "input mono", value: "{url}", readonly: true,
                        onfocus: move |_| { document::eval("document.activeElement?.select?.()"); } }
                    CopyButton { text: url.clone(), label: "Copia", show_label: true }
                }
                if let Some(e) = expires { span { class: "hint", "Valido fino a {e}." } }
            }
        }
    }
}

/// Dialogo per un link d'invito aperto o incollato: mostra la stanza e fa entrare.
#[component]
pub fn PendingInviteDialog() -> Element {
    let mut store = use_context::<Store>();
    let Some(token) = store.pending_invite.read().clone() else {
        return rsx! {};
    };
    // Serve la sessione col backend: si aspetta che ci sia.
    if store.api.read().is_none() {
        return rsx! {};
    }
    rsx! {
        InviteCard { key: "{token}", token, on_close: move |_| store.pending_invite.set(None) }
    }
}

#[component]
fn InviteCard(token: String, on_close: EventHandler<()>) -> Element {
    let mut store = use_context::<Store>();
    let t = token.clone();
    let info = use_resource(move || {
        let t = t.clone();
        async move {
            store
                .api()
                .invite_info(&t)
                .await
                .map_err(|e| format!("{e:#}"))
        }
    });
    let mut busy = use_signal(|| false);
    let join = move |i: InviteInfo| {
        let token = token.clone();
        busy.set(true);
        dioxus::core::spawn_forever(async move {
            let res: anyhow::Result<String> = async {
                let rid = store.api().accept_invite(&token).await?;
                if !i.already_member {
                    let id = matrix_sdk::ruma::RoomId::parse(&rid)?;
                    store.client().join_room_by_id(&id).await.mx()?;
                }
                Ok(rid)
            }
            .await;
            busy.set(false);
            if let Some(rid) = store.report(res) {
                store.selected.set(Some(rid));
                store.view.set(View::Rooms);
                on_close.call(());
            }
        });
    };
    let state = info.read().clone();
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            div { class: "modal invite-modal", role: "dialog", aria_label: "Invito",
                onclick: move |e| e.stop_propagation(),
                onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
                div { class: "modal-head",
                    div {
                        h2 { "Invito a una stanza" }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                div { class: "modal-body",
                    match state {
                        None => rsx! { span { class: "skeleton line" } span { class: "skeleton line" } },
                        Some(Err(e)) => rsx! {
                            div { class: "callout danger",
                                span { class: "callout-icon", Icon { name: "alert" } }
                                div { class: "callout-body", strong { "Link non utilizzabile" } p { "{e}" } }
                            }
                        },
                        Some(Ok(i)) => {
                            let name = i.room_name.clone().unwrap_or_else(|| "Stanza senza nome".into());
                            let exp = i.expires_at * 1000;
                            rsx! {
                                div { class: "invite-preview",
                                    span { class: "invite-room-icon", Icon { name: "hash" } }
                                    div { class: "list-meta",
                                        strong { "{name}" }
                                        span { "Invito di {short_name(&i.inviter)} · valido fino a {format_day(exp).to_lowercase()} {format_ts(exp)}" }
                                    }
                                }
                                div { class: "row end",
                                    button { r#type: "button", class: "btn ghost", onclick: move |_| on_close.call(()), "Annulla" }
                                    button { r#type: "button", class: "btn primary", disabled: busy(),
                                        onclick: {
                                            let i = i.clone();
                                            let mut join = join.clone();
                                            move |_| join(i.clone())
                                        },
                                        if busy() { Icon { name: "loader", class: "spin" } }
                                        if i.already_member { "Apri la stanza" } else { "Entra nella stanza" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::token_from;

    #[test]
    fn token_dal_link() {
        let t = "eyJh.eyJp-_9.sig_-x";
        assert_eq!(token_from(t).as_deref(), Some(t));
        assert_eq!(
            token_from(&format!("https://app.example/?invite={t}&x=1")).as_deref(),
            Some(t)
        );
        assert_eq!(token_from("ciao"), None);
        assert_eq!(token_from("https://app.example/?invite=a.b"), None);
    }
}
