//! Certificati radice per le connessioni HTTPS su Android.
//!
//! reqwest 0.13 con rustls verifica i certificati con `rustls-platform-verifier`, che su
//! Android chiama il `TrustManager` di sistema via JNI: senza l'inizializzazione JNI
//! (`rustls_platform_verifier::android::init_hosted`) e le sue classi Kotlin nell'APK, alla
//! prima connessione TLS va in panic («Expect rustls-platform-verifier to be initialized»).
//! Il task del login muore lì e la schermata resta su «Accesso in corso…».
//!
//! Qui si leggono invece i certificati delle CA di sistema dai file di Android e li si passa a
//! reqwest con `tls_certs_only`, che salta del tutto il verificatore di piattaforma.
use std::sync::OnceLock;

/// Cartelle delle CA di sistema: dal 14 sono nell'APEX di Conscrypt (aggiornabile dal
/// Play Store), prima in `/system`. Un file PEM per certificato.
const DIRS: &[&str] = &[
    "/apex/com.android.conscrypt/cacerts",
    "/system/etc/security/cacerts",
];

/// CA di sistema, lette una volta sola.
pub fn roots() -> Vec<reqwest::Certificate> {
    static ROOTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            for dir in DIRS {
                let certs = load(dir);
                if !certs.is_empty() {
                    tracing::info!("tls: {} CA di sistema da {dir}", certs.len());
                    return certs;
                }
            }
            tracing::warn!("tls: nessuna CA di sistema trovata");
            Vec::new()
        })
        .clone()
}

fn load(dir: &str) -> Vec<reqwest::Certificate> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::read(e.path()).ok())
        .filter_map(|pem| reqwest::Certificate::from_pem(&pem).ok())
        .collect()
}
