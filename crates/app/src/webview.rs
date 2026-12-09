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
