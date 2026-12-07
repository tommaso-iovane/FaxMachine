mod api;
mod highlight;
mod markdown;
mod matrix;
mod net;
mod notify;
mod persist;
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod rtc;
mod store;
mod thumb;
mod ui;
mod verify;
#[cfg(all(feature = "desktop", target_os = "linux"))]
mod webview;

use dioxus::prelude::*;

// Stili e tema devono esserci prima del primo frame, altrimenti per un istante si vede
// la pagina senza CSS (sfondo nero della webview e logo enorme). Su web `with_static_head`
// fa scrivere a `dx` i tag direttamente nell'index.html; sul desktop li inietta
// `desktop_config` con `with_custom_head`; solo su mobile restano i tag nel componente.
const MAIN_CSS: Asset = asset!(
    "/assets/main.css",
    AssetOptions::css().with_static_head(cfg!(feature = "web"))
);
// call.css sovrascrive main.css e deve venire dopo: `dx` non garantisce l'ordine dei tag
// statici, quindi su web resta nel componente (serve solo per le chiamate, niente flash).
const CALL_CSS: Asset = asset!("/assets/call.css");
const CALL_JS: Asset = asset!("/assets/call.js");
const SOUNDS_JS: Asset = asset!("/assets/sounds.js");
const EFFECTS_JS: Asset = asset!("/assets/effects.js");
// Segmentazione per gli effetti della webcam (MediaPipe): cartella copiata così com'è e
// caricata da effects.js solo quando si attiva un effetto (~9 MB di wasm).
const MEDIAPIPE: Asset = asset!("/assets/vendor/mediapipe", AssetOptions::folder());
// livekit-client incluso nell'app con versione fissa (vedi assets/vendor/README.md), non da
// un CDN: niente dipendenza da terzi e nessun cambio di versione a sorpresa. È già
// minificato, e `call.js` lo carica solo quando serve (prima chiamata o Impostazioni).
const LIVEKIT_JS: Asset = asset!(
    "/assets/vendor/livekit-client-2.26.2.umd.js",
    AssetOptions::js().with_minify(false).with_preload(false)
);
const THEME_JS: Asset = asset!(
    "/assets/theme.js",
    AssetOptions::js().with_static_head(cfg!(feature = "web"))
);

fn main() {
    #[cfg(feature = "desktop")]
    dioxus::LaunchBuilder::desktop()
        .with_cfg(desktop_config())
        .launch(App);
    #[cfg(not(feature = "desktop"))]
    dioxus::launch(App);
}

/// Finestra desktop senza la barra del titolo di sistema: la disegna
/// `ui::titlebar::Titlebar`. Su macOS la barra nativa diventa trasparente e
/// restano solo i semafori, che l'utente si aspetta (e con loro il menu globale).
#[cfg(feature = "desktop")]
fn desktop_config() -> dioxus::desktop::Config {
    use dioxus::desktop::{Config, LogicalSize, WindowBuilder};

    let window = WindowBuilder::new()
        .with_title("Fax Machine")
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(720.0, 480.0));
    #[cfg(target_os = "macos")]
    let window = {
        use dioxus::desktop::tao::platform::macos::WindowBuilderExtMacOS;
        window
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
    };
    #[cfg(not(target_os = "macos"))]
    let window = window.with_decorations(false);

    // Tema applicato in modo sincrono (script inline) e CSS bloccanti nell'<head>:
    // il primo frame è già quello definitivo.
    let head = format!(
        r#"<link rel="stylesheet" href="{MAIN_CSS}"><link rel="stylesheet" href="{CALL_CSS}"><script>{}</script>"#,
        include_str!("../assets/theme.js")
    );
    Config::new().with_window(window).with_custom_head(head)
}

/// Vero solo dove stili e tema non sono già nell'<head> della pagina (mobile).
const HEAD_IN_RSX: bool = !cfg!(any(feature = "web", feature = "desktop"));

#[component]
fn App() -> Element {
    let store = use_context_provider(store::Store::new);

    #[cfg(all(feature = "desktop", target_os = "linux"))]
    use_hook(webview::enable_media);

    #[cfg(all(debug_assertions, feature = "desktop"))]
    use_hook(dev_script);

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

    let lk_init = format!(
        "window.FAX_LIVEKIT_SRC = {:?}; window.FAX_MEDIAPIPE_BASE = {:?};",
        LIVEKIT_JS.to_string(),
        MEDIAPIPE.to_string()
    );
    rsx! {
        if HEAD_IN_RSX {
            document::Stylesheet { href: MAIN_CSS }
            document::Script { src: THEME_JS }
        }
        if !cfg!(feature = "desktop") {
            document::Stylesheet { href: CALL_CSS }
        }
        // L'URL di livekit-client va impostato prima di call.js, che lo legge al caricamento.
        document::Script { "{lk_init}" }
        document::Script { src: CALL_JS }
        document::Script { src: SOUNDS_JS }
        document::Script { src: EFFECTS_JS }
        document::Meta { name: "viewport", content: "width=device-width, initial-scale=1, viewport-fit=cover" }
        div { class: if cfg!(feature = "desktop") { "app-root framed" } else { "app-root" },
            {titlebar()}
            if store.client.read().is_some() {
                ui::shell::Shell {}
            } else {
                ui::login::Login {}
            }
        }
        ui::Toast {}
    }
}

/// Solo build di debug del desktop: con `FAX_DEV_SCRIPT=<file.js>` esegue il file
/// nella webview ogni volta che cambia e stampa il risultato su stderr. Serve a
/// pilotare l'app nei test: su Wayland non ci sono xdotool né screenshot.
#[cfg(all(debug_assertions, feature = "desktop"))]
fn dev_script() {
    let Some(path) = std::env::var_os("FAX_DEV_SCRIPT") else {
        return;
    };
    spawn(async move {
        let mut seen = None;
        loop {
            let _ = document::eval("await new Promise(r => setTimeout(r, 500)); return 0;").await;
            let Ok(mtime) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
                continue;
            };
            if seen == Some(mtime) {
                continue;
            }
            seen = Some(mtime);
            let Ok(code) = std::fs::read_to_string(&path) else {
                continue;
            };
            let res = document::eval(&code).await;
            eprintln!("[dev-script] {res:?}");
        }
    });
}

#[cfg(feature = "desktop")]
fn titlebar() -> Element {
    rsx! { ui::titlebar::Titlebar {} }
}

#[cfg(not(feature = "desktop"))]
fn titlebar() -> Element {
    rsx! {}
}
