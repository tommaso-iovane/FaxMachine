use dioxus::prelude::*;
use futures::FutureExt;

use crate::{matrix, store::Store, ui::icons::Icon};

/// Homeserver di produzione, proposto se l'utente non lo cambia. Si può sostituire in fase
/// di compilazione con la variabile `FAX_DEFAULT_HOMESERVER`.
const PROD_HOMESERVER: &str = match option_env!("FAX_DEFAULT_HOMESERVER") {
    Some(url) => url,
    None => "https://fax-machine.zimahome.casa",
};

/// Homeserver proposto nel web: l'origine della pagina, perché lo stesso host serve app,
/// `/_matrix` e `/api` (in produzione coincide con `PROD_HOMESERVER`).
#[cfg(target_arch = "wasm32")]
fn default_homeserver() -> String {
    web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_else(|| PROD_HOMESERVER.to_string())
}

/// Desktop e mobile: l'ambiente di produzione.
#[cfg(not(target_arch = "wasm32"))]
fn default_homeserver() -> String {
    PROD_HOMESERVER.to_string()
}

#[component]
pub fn Login() -> Element {
    let store = use_context::<Store>();
    let mut homeserver = use_signal(default_homeserver);
    let mut api_url = use_signal(String::new);
    let mut username = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut advanced = use_signal(|| false);

    let submit = move |evt: FormEvent| {
        evt.prevent_default();
        busy.set(true);
        spawn(async move {
            let hs = homeserver().trim().trim_end_matches('/').to_string();
            // Di default il backend è esposto sullo stesso host sotto /api.
            let api = if api_url().trim().is_empty() {
                hs.clone()
            } else {
                api_url().trim().to_string()
            };
            // Un panic nel login (es. TLS su Android) non deve lasciare il pulsante bloccato
            // su «Accesso in corso…»: lo si trasforma in un errore e si può riprovare.
            let (user, pass) = (username().trim().to_string(), password());
            let attempt = matrix::login(&hs, &api, &user, &pass);
            match std::panic::AssertUnwindSafe(attempt).catch_unwind().await {
                Ok(Ok((client, saved))) => store.start(client, &saved.api_url).await,
                Ok(Err(e)) => store.set_error(format!("Login fallito: {e}")),
                Err(_) => store.set_error("Login fallito: errore interno dell'app (vedi i log)"),
            }
            busy.set(false);
        });
    };

    rsx! {
        div { class: "login",
            div { class: "login-glow" }
            div { class: "login-wrap",
                div { class: "brand brand-lg",
                    span { class: "brand-mark", Icon { name: "logo" } }
                    span { "Fax Machine" }
                }
                form { class: "card login-card", onsubmit: submit,
                    div { class: "card-head center",
                        h1 { "Bentornato" }
                        p { class: "muted", "Accedi con l'account fornito dall'amministratore." }
                    }
                    div { class: "field",
                        label { r#for: "hs", "Server" }
                        div { class: "input-icon",
                            Icon { name: "server" }
                            input { id: "hs", class: "input", value: "{homeserver}", inputmode: "url",
                                oninput: move |e| homeserver.set(e.value()) }
                        }
                    }
                    div { class: "field",
                        label { r#for: "user", "Utente" }
                        input { id: "user", class: "input", value: "{username}", placeholder: "mario.rossi",
                            autocomplete: "username", required: true, oninput: move |e| username.set(e.value()) }
                    }
                    div { class: "field",
                        label { r#for: "pw", "Password" }
                        input { id: "pw", class: "input", r#type: "password", value: "{password}", placeholder: "••••••••••",
                            autocomplete: "current-password", required: true, oninput: move |e| password.set(e.value()) }
                    }
                    button { r#type: "button", class: "link-btn", onclick: move |_| advanced.toggle(),
                        Icon { name: "chevron-right", class: if advanced() { "rot90" } else { "" } }
                        "Impostazioni avanzate"
                    }
                    if advanced() {
                        div { class: "field reveal",
                            label { r#for: "api", "URL backend" }
                            input { id: "api", class: "input", value: "{api_url}", placeholder: "Vuoto = stesso host del server",
                                oninput: move |e| api_url.set(e.value()) }
                        }
                    }
                    button { r#type: "submit", class: "btn primary block lg", disabled: busy(),
                        if busy() { Icon { name: "loader", class: "spin" } "Accesso in corso…" } else { "Accedi" }
                    }
                }
                p { class: "login-foot", Icon { name: "lock" } "Comunicazioni su Matrix, con cifratura end-to-end opzionale." }
            }
        }
    }
}
