mod api;
mod markdown;
mod matrix;
mod persist;
mod store;
mod ui;
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod webview;

use dioxus::prelude::*;

const MAIN_CSS: Asset = asset!("/assets/main.css");
const CALL_CSS: Asset = asset!("/assets/call.css");
const CALL_JS: Asset = asset!("/assets/call.js");
const THEME_JS: Asset = asset!("/assets/theme.js");

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let store = use_context_provider(store::Store::new);

    #[cfg(all(feature = "desktop", target_os = "linux"))]
    use_hook(webview::enable_media);

    // Al primo avvio prova a ripristinare la sessione salvata.
    use_hook(move || {
        if let Some(saved) = persist::load() {
            spawn(async move {
                match matrix::restore(&saved).await {
                    Ok(client) => store.start(client, &saved.api_url).await,
                    Err(e) => {
                        persist::clear();
                        store.set_error(format!("Sessione scaduta: {e}"));
                    }
                }
            });
        }
    });

    rsx! {
        document::Stylesheet { href: MAIN_CSS }
        document::Stylesheet { href: CALL_CSS }
        document::Script { src: THEME_JS }
        document::Script { src: CALL_JS }
        document::Meta { name: "viewport", content: "width=device-width, initial-scale=1, viewport-fit=cover" }
        if store.client.read().is_some() {
            ui::shell::Shell {}
        } else {
            ui::login::Login {}
        }
        ui::Toast {}
    }
}
