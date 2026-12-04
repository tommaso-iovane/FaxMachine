//! Pannello amministratore: creazione e disattivazione account.
use dioxus::prelude::*;
use shared::CreateUserRequest;

use crate::{
    store::Store,
    ui::icons::{Avatar, Icon},
};

#[component]
pub fn AdminPanel() -> Element {
    let store = use_context::<Store>();
    let mut users =
        use_resource(
            move || async move { store.api().list_users().await.map_err(|e| e.to_string()) },
        );
    let mut username = use_signal(String::new);
    let mut displayname = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut admin = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut confirm = use_signal(|| None::<String>);

    let create = move |evt: FormEvent| {
        evt.prevent_default();
        busy.set(true);
        spawn(async move {
            let req = CreateUserRequest {
                username: username().trim().to_string(),
                password: password(),
                displayname: Some(displayname().trim().to_string()).filter(|s| !s.is_empty()),
                admin: admin(),
            };
            if store.report(store.api().create_user(&req).await).is_some() {
                username.set(String::new());
                displayname.set(String::new());
                password.set(String::new());
                admin.set(false);
                users.restart();
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "page admin scroll",
            div { class: "page-head",
                div {
                    h2 { "Amministrazione" }
                    p { class: "muted", "La registrazione libera è disabilitata: gli account si creano solo da qui." }
                }
            }
            div { class: "admin-grid",
                form { class: "card", onsubmit: create,
                    div { class: "card-head",
                        h3 { Icon { name: "user-plus" } " Nuovo account" }
                    }
                    div { class: "field",
                        label { r#for: "au", "Username" }
                        input { id: "au", class: "input", value: "{username}", required: true, placeholder: "mario.rossi",
                            oninput: move |e| username.set(e.value()) }
                    }
                    div { class: "field",
                        label { r#for: "ad", "Nome visualizzato" }
                        input { id: "ad", class: "input", value: "{displayname}", placeholder: "Mario Rossi",
                            oninput: move |e| displayname.set(e.value()) }
                    }
                    div { class: "field",
                        label { r#for: "ap", "Password iniziale" }
                        input { id: "ap", class: "input", r#type: "password", value: "{password}", required: true, minlength: 10,
                            oninput: move |e| password.set(e.value()) }
                        span { class: "hint", "Almeno 10 caratteri, senza spazi." }
                    }
                    label { class: "switch-row",
                        span { class: "switch-text",
                            strong { "Amministratore" }
                            span { class: "muted", "Può creare e disattivare account." }
                        }
                        input { r#type: "checkbox", class: "switch", checked: admin(), onchange: move |e| admin.set(e.checked()) }
                    }
                    button { r#type: "submit", class: "btn primary block", disabled: busy(),
                        if busy() { Icon { name: "loader", class: "spin" } "Creazione…" } else { "Crea account" }
                    }
                }
                div { class: "list-card",
                    div { class: "list-head",
                        h3 { "Utenti" }
                        if let Some(Ok(l)) = &*users.read() { span { class: "pill", "{l.len()}" } }
                    }
                    match &*users.read() {
                        None => rsx! {
                            for i in 0..4 { div { key: "{i}", class: "skeleton-row", span { class: "skeleton circle" } span { class: "skeleton line" } } }
                        },
                        Some(Err(e)) => rsx! { div { class: "callout danger", span { class: "callout-icon", Icon { name: "alert" } } p { "{e}" } } },
                        Some(Ok(list)) => rsx! {
                            for u in list.clone() {
                                div { key: "{u.user_id}", class: "list-item",
                                    Avatar { seed: u.user_id.clone(), label: u.displayname.clone().unwrap_or_else(|| u.user_id.clone()) }
                                    div { class: "list-meta",
                                        strong { {u.displayname.clone().unwrap_or_else(|| crate::ui::short_name(&u.user_id))} }
                                        span { "{u.user_id}" }
                                    }
                                    if u.admin { span { class: "pill primary", "Admin" } } else { span { class: "pill", "Utente" } }
                                    if confirm().as_deref() == Some(u.user_id.as_str()) {
                                        div { class: "confirm reveal",
                                            button { class: "btn ghost sm", onclick: move |_| confirm.set(None), "Annulla" }
                                            button { class: "btn danger sm",
                                                onclick: { let id = u.user_id.clone(); move |_| { let id = id.clone(); async move {
                                                    confirm.set(None);
                                                    if store.report(store.api().deactivate_user(&id).await).is_some() { users.restart(); }
                                                }}},
                                                "Disattiva"
                                            }
                                        }
                                    } else {
                                        button { class: "icon-btn ghost sm danger-hover", title: "Disattiva account",
                                            onclick: { let id = u.user_id.clone(); move |_| confirm.set(Some(id.clone())) },
                                            Icon { name: "user-x" }
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}
