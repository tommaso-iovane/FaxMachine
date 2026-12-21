//! Impostazioni della webview desktop su Linux (WebKitGTK).
//!
//! WebKitGTK tiene spenti WebRTC e `getUserMedia` di default, e nega ogni
//! richiesta di permesso che nessuno gestisce: senza questo livekit-client
//! risponde «LiveKit doesn't seem to be supported on this browser». Lo stesso vale
//! per le notifiche: senza un permesso esplicito `Notification.requestPermission()`
//! risponde sempre `denied`.

use dioxus::desktop::wry::WebViewExtUnix;
use webkit2gtk::{
    NotificationPermissionRequest, PermissionRequestExt, SettingsExt, UserMediaPermissionRequest,
    WebViewExt, glib::prelude::ObjectExt as _,
};

/// Accende WebRTC e i media nella webview e concede microfono, camera,
/// condivisione schermo e notifiche di sistema (mostrate da WebKitGTK via D-Bus). Va chiamata dentro l'app (serve il contesto desktop).
pub fn enable_media() {
    let webview = dioxus::desktop::window().webview.webview();
    if let Some(settings) = WebViewExt::settings(&webview) {
        settings.set_enable_webrtc(true);
        settings.set_enable_media_stream(true);
        settings.set_enable_mediasource(true);
        settings.set_enable_encrypted_media(true);
        settings.set_media_playback_requires_user_gesture(false);
    }
    webview.connect_permission_request(|_, request| {
        if request.is::<UserMediaPermissionRequest>()
            || request.is::<NotificationPermissionRequest>()
        {
            request.allow();
            true
        } else {
            false
        }
    });
}

/// Immagine negli appunti di sistema, in PNG. WebKitGTK non mette le immagini incollate
/// in `clipboardData` (niente file nell'evento `paste`), quindi il composer le chiede qui.
/// Va chiamata dal thread principale (quello del ciclo GTK, dove gira il VirtualDom).
pub async fn clipboard_image() -> Option<Vec<u8>> {
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let (tx, rx) = futures::channel::oneshot::channel();
    clipboard.request_image(move |_, pixbuf| {
        let _ = tx.send(pixbuf.and_then(|p| p.save_to_bufferv("png", &[]).ok()));
    });
    rx.await.ok().flatten()
}

/// Mette un'immagine (qualsiasi formato letto da gdk-pixbuf) negli appunti di sistema.
/// Falso se il formato non è leggibile: allora ci prova la pagina.
pub fn set_clipboard_image(bytes: &[u8]) -> bool {
    use gtk::gdk_pixbuf::prelude::*;
    let loader = gtk::gdk_pixbuf::PixbufLoader::new();
    let written = loader.write(bytes).is_ok();
    if loader.close().is_err() || !written {
        return false;
    }
    let Some(pixbuf) = loader.pixbuf() else {
        return false;
    };
    gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_image(&pixbuf);
    true
}
