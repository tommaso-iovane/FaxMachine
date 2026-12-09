//! Pannello amministratore: creazione e disattivazione account, ruolo admin e password.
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
    // Utente di cui si sta reimpostando la password (dialogo).
    let mut resetting = use_signal(|| None::<(String, String)>);
    // Cambi di ruolo in corso, per disabilitare il pulsante.
    let mut toggling = use_signal(|| None::<String>);
    let me = store
        .client
        .read()
        .as_ref()
        .and_then(|c| c.user_id().map(|u| u.to_string()))
        .unwrap_or_default();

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
                                    if u.user_id != me {
                                        button {
                                            class: if u.admin { "icon-btn ghost sm active" } else { "icon-btn ghost sm" },
                                            title: if u.admin { "Revoca il ruolo di amministratore" } else { "Rendi amministratore" },
                                            disabled: toggling().is_some(),
                                            onclick: {
                                                let (id, admin) = (u.user_id.clone(), u.admin);
                                                move |_| {
                                                    let id = id.clone();
                                                    toggling.set(Some(id.clone()));
                                                    spawn(async move {
                                                        if store.report(store.api().set_admin(&id, !admin).await).is_some() {
                                                            users.restart();
                                                        }
                                                        toggling.set(None);
                                                    });
                                                }
                                            },
                                            if toggling().as_deref() == Some(u.user_id.as_str()) {
                                                Icon { name: "loader", class: "spin" }
                                            } else {
                                                Icon { name: "shield" }
                                            }
                                        }
                                    }
                                    button { class: "icon-btn ghost sm", title: "Reimposta la password",
                                        onclick: {
                                            let id = u.user_id.clone();
                                            let name = u.displayname.clone().unwrap_or_else(|| crate::ui::short_name(&u.user_id));
                                            move |_| resetting.set(Some((id.clone(), name.clone())))
                                        },
                                        Icon { name: "key" }
                                    }
                                    if u.user_id == me {
                                    } else if confirm().as_deref() == Some(u.user_id.as_str()) {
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
            if let Some((id, name)) = resetting() {
                ResetPasswordDialog { user_id: id, name, on_close: move |_| resetting.set(None) }
            }
        }
    }
}

/// Password casuale di 20 caratteri alfanumerici (niente spazi: passa in un comando admin).
fn random_password() -> String {
    use matrix_sdk::ruma::TransactionId;
    let mut s = String::new();
    while s.len() < 20 {
        s.extend(
            TransactionId::new()
                .as_str()
                .chars()
                .filter(char::is_ascii_alphanumeric),
        );
    }
    s.truncate(20);
    s
}

/// Nuova password per un altro utente, scelta o generata dall'admin.
#[component]
fn ResetPasswordDialog(user_id: String, name: String, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut password = use_signal(String::new);
    let mut visible = use_signal(|| false);
    let mut logout = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut done = use_signal(|| false);

    let pw = password();
    let invalid = pw.chars().count() < 10 || pw.chars().any(char::is_whitespace);
    let uid = user_id.clone();
    let submit = move |evt: FormEvent| {
        evt.prevent_default();
        let uid = uid.clone();
        busy.set(true);
        spawn(async move {
            let res = store
                .api()
                .reset_password(&uid, &password(), logout())
                .await;
            if store.report(res).is_some() {
                done.set(true);
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()),
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { on_close.call(()) },
            form { class: "modal", onclick: move |e| e.stop_propagation(), onsubmit: submit,
                div { class: "modal-head",
                    div {
                        h2 { "Reimposta la password" }
                        p { class: "muted", "{name} · {user_id}" }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                        onclick: move |_| on_close.call(()), Icon { name: "x" } }
                }
                if done() {
                    div { class: "modal-body",
                        div { class: "callout success",
                            span { class: "callout-icon", Icon { name: "check" } }
                            p { "Password aggiornata. Comunicala a {name} in modo sicuro: non verrà più mostrata." }
                        }
                        div { class: "field",
                            label { r#for: "rp-done", "Nuova password" }
                            input { id: "rp-done", class: "input mono", value: "{password}", readonly: true,
                                onfocus: move |_| { document::eval("document.getElementById('rp-done').select()"); } }
                        }
                    }
                    div { class: "modal-foot",
                        button { r#type: "button", class: "btn primary", onclick: move |_| on_close.call(()), "Fatto" }
                    }
                } else {
                    div { class: "modal-body",
                        div { class: "field",
                            label { r#for: "rp", "Nuova password" }
                            div { class: "row",
                                input { id: "rp", class: "input mono grow", r#type: if visible() { "text" } else { "password" },
                                    value: "{password}", required: true, minlength: 10, autocomplete: "new-password",
                                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                                    oninput: move |e| password.set(e.value()) }
                                button { r#type: "button", class: "btn", title: "Genera una password casuale",
                                    onclick: move |_| { password.set(random_password()); visible.set(true); },
                                    Icon { name: "sparkles" } "Genera"
                                }
                            }
                            span { class: "hint", "Almeno 10 caratteri, senza spazi." }
                        }
                        label { class: "switch-row",
                            span { class: "switch-text",
                                strong { "Disconnetti tutte le sessioni" }
                                span { class: "muted", "L'utente dovrà rifare l'accesso su ogni dispositivo." }
                            }
                            input { r#type: "checkbox", class: "switch", checked: logout(), onchange: move |e| logout.set(e.checked()) }
                        }
                    }
                    div { class: "modal-foot",
                        button { r#type: "button", class: "btn", onclick: move |_| on_close.call(()), "Annulla" }
                        button { r#type: "submit", class: "btn primary", disabled: busy() || invalid,
                            if busy() { Icon { name: "loader", class: "spin" } "Salvataggio…" } else { "Reimposta" }
                        }
                    }
                }
            }
        }
    }
}
