//! Impostazioni della webview desktop su Windows (WebView2).
//!
//! WebView2 chiede all'utente il permesso per microfono, camera e notifiche con una sua
//! finestra a ogni richiesta che nessuno gestisce. Qui li concediamo in automatico, come
//! su Linux (`webview.rs`). Il contesto sicuro, senza cui `getUserMedia` non esiste, lo dà
//! il flag di Chromium in `desktop_config` (`main.rs`).

use dioxus::desktop::wry::WebViewExtWindows;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
    COREWEBVIEW2_PERMISSION_KIND_CAMERA, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
    COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS, COREWEBVIEW2_PERMISSION_STATE_ALLOW,
};
use webview2_com::PermissionRequestedEventHandler;

/// Permessi concessi senza chiedere.
const ALLOWED: [COREWEBVIEW2_PERMISSION_KIND; 4] = [
    COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
    COREWEBVIEW2_PERMISSION_KIND_CAMERA,
    COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS,
    COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY,
];

/// Concede microfono, camera, notifiche e riproduzione automatica. Va chiamata dentro
/// l'app (serve il contesto desktop).
pub fn enable_media() {
    let webview = dioxus::desktop::window().webview.webview();
    let handler = PermissionRequestedEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        // SAFETY: `args` è un oggetto COM valido per tutta la durata del callback.
        unsafe { args.PermissionKind(&mut kind)? };
        if ALLOWED.contains(&kind) {
            // SAFETY: come sopra.
            unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)? };
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: `webview` è la WebView2 viva della finestra, usata dal thread dell'interfaccia.
    if let Err(e) = unsafe { webview.add_PermissionRequested(&handler, &mut token) } {
        tracing::warn!("permessi della webview non configurati: {e}");
    }
}
