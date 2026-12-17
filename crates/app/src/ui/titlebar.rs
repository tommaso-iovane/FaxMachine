//! Barra del titolo personalizzata dell'app desktop.
//!
//! La finestra nasce senza decorazioni di sistema (vedi `desktop_config` in
//! `main.rs`): trascinamento, doppio clic per massimizzare e i pulsanti
//! riduci/massimizza/chiudi passano da qui. Su macOS restano i semafori nativi
//! (barra trasparente sopra il contenuto), quindi la barra disegna solo il
//! titolo e lascia lo spazio a sinistra.

use dioxus::desktop::{
    WindowEvent,
    tao::{event::Event, window::ResizeDirection},
    use_window, use_wry_event_handler,
};
use dioxus::prelude::*;

use crate::{
    store::{Store, View},
    ui::icons::Icon,
};

#[component]
pub fn Titlebar() -> Element {
    let store = use_context::<Store>();
    let window = use_window();
    let mut maximized = use_signal({
        let window = window.clone();
        move || window.is_maximized()
    });
    let mut focused = use_signal(|| true);
    let mut fullscreen = use_signal({
        let window = window.clone();
        move || window.fullscreen().is_some()
    });

    // Tiene allineato lo stato «massimizzata» (cambia anche da tastiera o dal
    // window manager) e quello del focus, che attenua la barra.
    {
        let window = window.clone();
        use_wry_event_handler(move |event, _| {
            if let Event::WindowEvent {
                event, window_id, ..
            } = event
            {
                if *window_id != window.id() {
                    return;
                }
                match event {
                    WindowEvent::Resized(_) => {
                        let m = window.is_maximized();
                        if *maximized.peek() != m {
                            maximized.set(m);
                        }
                        let f = window.fullscreen().is_some();
                        if *fullscreen.peek() != f {
                            fullscreen.set(f);
                        }
                    }
                    WindowEvent::Focused(f) => focused.set(*f),
                    _ => {}
                }
            }
        });
    }

    let title = match *store.view.read() {
        View::Settings => Some("Impostazioni".to_string()),
        View::Admin => Some("Amministrazione".to_string()),
        View::Rooms => {
            let selected = store.selected.read();
            let rooms = store.rooms.read();
            selected
                .as_ref()
                .and_then(|id| rooms.iter().find(|r| &r.room_id == id))
                .map(|r| r.name.clone())
        }
    };
    let in_call = store.call.read().room_id.is_some();
    let mac = cfg!(target_os = "macos");

    let w_drag = window.clone();
    let w_max = window.clone();
    let w_min = window.clone();
    let w_toggle = window.clone();
    let w_close = window.clone();
    let max_icon: &'static str = if maximized() {
        "win-restore"
    } else {
        "win-max"
    };
    let max_title = if maximized() {
        "Ripristina"
    } else {
        "Massimizza"
    };
    let class = format!(
        "titlebar{}{}",
        if focused() { "" } else { " blurred" },
        if mac { " mac" } else { "" }
    );

    // Senza decorazioni il bordo per ridimensionare di tao è di soli 5 px: le maniglie
    // HTML lungo i bordi lo allargano. Su macOS il bordo nativo c'è già.
    let resizable = !mac && !maximized() && !fullscreen();

    rsx! {
        if resizable {
            ResizeHandles {}
        }
        header { class: "{class}",
            onmousedown: move |e| {
                // Solo tasto sinistro: il destro resta al menu contestuale.
                if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                    w_drag.drag();
                }
            },
            ondoubleclick: move |_| w_max.toggle_maximized(),
            div { class: "titlebar-brand",
                if !mac {
                    span { class: "titlebar-mark", Icon { name: "logo" } }
                }
                span { class: "titlebar-name", "Fax Machine" }
            }
            div { class: "titlebar-title",
                if let Some(t) = title {
                    span { class: "titlebar-sep", "/" }
                    span { class: "titlebar-room", "{t}" }
                }
                if in_call {
                    span { class: "titlebar-live", span { class: "dot" } "In chiamata" }
                }
            }
            if !mac {
                div { class: "titlebar-controls",
                    onmousedown: move |e| e.stop_propagation(),
                    ondoubleclick: move |e| e.stop_propagation(),
                    button { class: "win-btn", title: "Riduci a icona",
                        onclick: move |_| w_min.set_minimized(true),
                        Icon { name: "win-min" } }
                    button { class: "win-btn", title: "{max_title}",
                        onclick: move |_| w_toggle.toggle_maximized(),
                        Icon { name: max_icon } }
                    button { class: "win-btn close", title: "Chiudi",
                        onclick: move |_| w_close.close(),
                        Icon { name: "x" } }
                }
            }
        }
    }
}

/// Bordi e angoli della finestra senza decorazioni: premendo il tasto sinistro il
/// ridimensionamento passa al window manager (`drag_resize_window`).
#[component]
fn ResizeHandles() -> Element {
    let window = use_window();
    const EDGES: [(&str, ResizeDirection); 8] = [
        ("n", ResizeDirection::North),
        ("s", ResizeDirection::South),
        ("e", ResizeDirection::East),
        ("w", ResizeDirection::West),
        ("ne", ResizeDirection::NorthEast),
        ("nw", ResizeDirection::NorthWest),
        ("se", ResizeDirection::SouthEast),
        ("sw", ResizeDirection::SouthWest),
    ];
    rsx! {
        for (name, dir) in EDGES {
            div {
                key: "{name}",
                class: "resize-handle {name}",
                "aria-hidden": "true",
                onmousedown: {
                    let window = window.clone();
                    move |e: MouseEvent| {
                        if e.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                            e.prevent_default();
                            e.stop_propagation();
                            let _ = window.drag_resize_window(dir);
                        }
                    }
                },
            }
        }
    }
}
