//! Selettore di GIF (KLIPY, tramite il backend), come su Discord: tendenze all'apertura,
//! ricerca mentre si scrive, un clic per inviare.
use dioxus::prelude::*;
use shared::Gif;

use crate::{store::Store, ui::icons::Icon};

/// Attesa dopo l'ultimo tasto prima di cercare.
const DEBOUNCE_MS: u64 = 350;

#[component]
pub fn GifPicker(on_pick: EventHandler<Gif>, on_close: EventHandler<()>) -> Element {
    let store = use_context::<Store>();
    let mut query = use_signal(String::new);
    let mut gifs = use_signal(Vec::<Gif>::new);
    let mut next = use_signal(|| None::<u32>);
    let mut loading = use_signal(|| true);
    let mut error = use_signal(|| None::<String>);
    // Numero della ricerca: le risposte di ricerche superate si scartano.
    let mut generation = use_signal(|| 0u64);

    let mut load = move |q: String, page_n: u32, wait: bool| {
        let gen_now = *generation.peek() + 1;
        generation.set(gen_now);
        loading.set(true);
        spawn(async move {
            if wait {
                sleep_ms(DEBOUNCE_MS).await;
                if *generation.peek() != gen_now {
                    return;
                }
            }
            let res = store.api().gifs(&q, page_n).await;
            if *generation.peek() != gen_now {
                return;
            }
            match res {
                Ok(res_page) => {
                    if page_n <= 1 {
                        gifs.set(res_page.gifs);
                    } else {
                        gifs.write().extend(res_page.gifs);
                    }
                    next.set(res_page.next);
                    error.set(None);
                }
                Err(e) => error.set(Some(format!("{e:#}"))),
            }
            loading.set(false);
        });
    };
    use_hook(move || load(String::new(), 1, false));

    let list = gifs();
    rsx! {
        div { class: "gif-picker", role: "dialog", aria_label: "GIF",
            onclick: move |e| e.stop_propagation(),
            onkeydown: move |e: KeyboardEvent| if e.key() == Key::Escape { e.stop_propagation(); on_close.call(()) },
            div { class: "emoji-picker-head",
                div { class: "input-icon grow",
                    Icon { name: "search" }
                    input { class: "input sm", placeholder: "Search KLIPY", value: "{query}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| {
                            query.set(e.value());
                            load(e.value().trim().to_string(), 1, true);
                        },
                    }
                }
                button { r#type: "button", class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| on_close.call(()), Icon { name: "x" } }
            }
            div { class: "emoji-section-title",
                if query().trim().is_empty() { "Di tendenza" } else { "Risultati" }
            }
            // Scorre in verticale: le colonne (masonry) stanno in un blocco interno senza
            // altezza fissa, altrimenti il multi-colonna crea colonne nuove di lato.
            div { class: "gif-grid",
                onscroll: move |e: ScrollEvent| {
                    let d = e.data();
                    let left = d.scroll_height() as f64 - d.client_height() as f64 - d.scroll_top();
                    if left < 300.0 && !*loading.peek() && error.peek().is_none()
                        && let Some(n) = *next.peek()
                    {
                        load(query.peek().trim().to_string(), n, false);
                    }
                },
                if let Some(e) = error() {
                    div { class: "emoji-empty muted", "GIF non disponibili: {e}" }
                } else if list.is_empty() && !loading() {
                    div { class: "emoji-empty muted", "Nessuna GIF trovata" }
                }
                div { class: "gif-cols",
                    for g in list {
                        button { key: "{g.id}", r#type: "button", class: "gif-btn", title: "{g.title}",
                            style: "aspect-ratio: {g.preview_width.max(1)} / {g.preview_height.max(1)}",
                            onclick: {
                                let g = g.clone();
                                move |_| on_pick.call(g.clone())
                            },
                            img { src: "{g.preview}", alt: "{g.title}", loading: "lazy", referrerpolicy: "no-referrer" }
                        }
                    }
                }
            }
            div { class: "gif-foot",
                if loading() {
                    span { class: "muted small", Icon { name: "loader", class: "spin" } " Caricamento…" }
                } else if let Some(n) = next() {
                    button { r#type: "button", class: "btn ghost sm",
                        onclick: move |_| load(query().trim().to_string(), n, false),
                        "Altre GIF"
                    }
                }
                span { class: "gif-attribution", "Powered by KLIPY" }
            }
        }
    }
}

async fn sleep_ms(ms: u64) {
    matrix_sdk::sleep::sleep(std::time::Duration::from_millis(ms)).await;
}
