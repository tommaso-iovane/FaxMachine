//! Dialogo globale della verifica delle sessioni (vedi `crate::verify`).
use dioxus::prelude::*;

use crate::{
    store::Store,
    ui::icons::Icon,
    verify::{self, Phase},
};

#[component]
pub fn VerificationDialog() -> Element {
    let store = use_context::<Store>();
    let mut busy = use_signal(|| false);
    let Some(flow) = store.verification.read().clone() else {
        return rsx! {};
    };

    let run = move |what: &'static str| {
        spawn(async move {
            busy.set(true);
            let res = match what {
                "accept" => verify::accept(store).await,
                "confirm" => verify::confirm(store).await,
                "mismatch" => verify::mismatch(store).await,
                _ => {
                    verify::cancel(store).await;
                    Ok(())
                }
            };
            store.report(res);
            busy.set(false);
        });
    };
    let close = move |_| run("cancel");
    let finished = matches!(flow.phase, Phase::Done | Phase::Cancelled(_));

    rsx! {
        div { class: "modal-backdrop",
            div { class: "modal verify-modal", role: "dialog", "aria-modal": "true",
                div { class: "modal-head",
                    div {
                        h2 { Icon { name: "shield" } " Verifica della sessione" }
                        p { class: "muted", "{flow.other}" }
                    }
                    button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi", onclick: close, Icon { name: "x" } }
                }
                div { class: "modal-body",
                    match &flow.phase {
                        Phase::Waiting => rsx! {
                            p { "Apri Fax Machine sull'altra sessione e accetta la richiesta di verifica." }
                            div { class: "verify-wait", Icon { name: "loader", class: "spin" } "In attesa dell'altra sessione…" }
                        },
                        Phase::Incoming => rsx! {
                            p { "Un'altra tua sessione chiede di essere verificata. Accetta solo se l'hai avviata tu." }
                        },
                        Phase::Starting => rsx! {
                            div { class: "verify-wait", Icon { name: "loader", class: "spin" } "Scambio delle chiavi…" }
                        },
                        Phase::Emojis(list) => rsx! {
                            p { "Controlla che sull'altra sessione compaiano le stesse emoji, nello stesso ordine." }
                            div { class: "sas-emojis",
                                for (i, (sym, name)) in list.iter().enumerate() {
                                    div { key: "{i}", class: "sas-emoji",
                                        span { class: "sas-symbol", "{sym}" }
                                        span { class: "sas-name", "{name}" }
                                    }
                                }
                            }
                        },
                        Phase::Confirmed => rsx! {
                            div { class: "verify-wait", Icon { name: "loader", class: "spin" } "In attesa della conferma dell'altra sessione…" }
                        },
                        Phase::Done => rsx! {
                            div { class: "callout success",
                                span { class: "callout-icon", Icon { name: "check" } }
                                p { "Sessione verificata: i messaggi cifrati si scambiano in sicurezza." }
                            }
                        },
                        Phase::Cancelled(why) => rsx! {
                            div { class: "callout danger",
                                span { class: "callout-icon", Icon { name: "alert" } }
                                p { "{why}" }
                            }
                        },
                    }
                }
                div { class: "modal-foot",
                    match &flow.phase {
                        Phase::Incoming => rsx! {
                            button { class: "btn", disabled: busy(), onclick: close, "Rifiuta" }
                            button { class: "btn primary", disabled: busy(), onclick: move |_| run("accept"), "Accetta" }
                        },
                        Phase::Emojis(_) => rsx! {
                            button { class: "btn danger", disabled: busy(), onclick: move |_| run("mismatch"), "Non corrispondono" }
                            button { class: "btn primary", disabled: busy(), onclick: move |_| run("confirm"), "Corrispondono" }
                        },
                        _ if finished => rsx! {
                            button { class: "btn primary", onclick: close, "Chiudi" }
                        },
                        _ => rsx! {
                            button { class: "btn", disabled: busy(), onclick: close, "Annulla" }
                        },
                    }
                }
            }
        }
    }
}
