//! Aggiornamento automatico dei client dalle release GitHub del progetto.
//!
//! All'avvio (e poi ogni qualche ora) si legge l'elenco delle release, si prende la versione
//! più alta (non l'ultima pubblicata: una release con un numero sbagliato non deve
//! «tornare indietro») e, se è più nuova di quella in esecuzione, si scarica il pacchetto
//! della piattaforma, lo si controlla e lo si installa.
//!
//! Dimensione e SHA-256 attesi vengono da `release.json`, il manifesto allegato alla release
//! e firmato fuori da GitHub (`scripts/sign-release.sh`): chi controllasse il repository o la
//! CI non può far installare niente. È firmata anche la versione, così un pacchetto vecchio
//! non si può ripresentare come nuovo. Senza un manifesto valido non si installa nulla.
//!
//!
//! - **Windows**: l'eseguibile in uso si rinomina in `.old` (Windows lo permette, non la
//!   sovrascrittura) e l'installer NSIS gira in silenzio (`/S`) nella stessa cartella.
//!   Se la cartella non è scrivibile (installazione MSI in Program Files) si apre
//!   l'installer normale al clic dell'utente.
//! - **Linux, AppImage**: il nuovo file sostituisce quello in `$APPIMAGE` (l'istanza in
//!   esecuzione tiene aperto il vecchio).
//! - **Linux, .deb**: serve root, quindi si installa al clic con `pkexec apt-get install`.
//! - **macOS**: il bundle `.app` nuovo si estrae accanto al vecchio e uno script in
//!   attesa della chiusura dell'app li scambia: a bundle sostituito l'app in esecuzione
//!   non troverebbe più i suoi asset.
//! - **Android**: l'installazione silenziosa non è permessa; al clic si apre l'APK nel
//!   browser e l'installazione la conferma l'utente.
//!
//! Le build di debug non si aggiornano (si forza con `FAX_UPDATE=1`); `FAX_UPDATE=0`
//! spegne l'aggiornamento anche in release.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, anyhow, bail};
use dioxus::prelude::*;
use serde::Deserialize;

/// Repository delle release (`proprietario/nome`).
const REPO: &str = match option_env!("FAX_UPDATE_REPO") {
    Some(r) => r,
    None => "tommaso-iovane/FaxMachine",
};
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Primo controllo dopo l'avvio (la sessione ha la precedenza sulla rete) e intervallo.
const FIRST_CHECK_MS: u32 = 20_000;
const CHECK_EVERY_MS: u32 = 6 * 60 * 60 * 1000;

/// Stato mostrato dal banner degli aggiornamenti.
#[derive(Clone, PartialEq, Default)]
#[cfg_attr(target_os = "android", allow(dead_code))]
pub enum Status {
    #[default]
    Idle,
    /// Nuova versione che si installa solo col consenso dell'utente (.deb, MSI, Android).
    Available {
        version: String,
    },
    Installing {
        version: String,
    },
    /// Installata: diventa attiva al riavvio.
    Installed {
        version: String,
    },
    Failed {
        version: String,
        error: String,
    },
}

pub static STATUS: GlobalSignal<Status> = Signal::global(Status::default);

/// Esito dell'ultimo controllo, mostrato in Impostazioni → Versione.
#[derive(Clone, PartialEq, Default)]
pub enum Check {
    #[default]
    Never,
    Running,
    /// Nessuna versione più nuova di quella in uso.
    UpToDate,
    /// Trovata una versione più nuova: lo stato preciso è in [`STATUS`].
    Found,
    /// Controllo non riuscito, o installazione che non si aggiorna da sola.
    Error(String),
}

pub static CHECK: GlobalSignal<Check> = Signal::global(Check::default);
/// Il banner è stato chiuso (vale fino al prossimo cambio di stato).
pub static DISMISSED: GlobalSignal<bool> = Signal::global(|| false);

/// Azione rimandata al clic dell'utente. I pacchetti portano lo SHA-256 da ricontrollare.
enum Pending {
    #[cfg(target_os = "linux")]
    Deb(PathBuf, String),
    #[cfg(target_os = "windows")]
    Installer(PathBuf, String),
    #[cfg(target_os = "android")]
    OpenUrl(String),
}

static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);
/// Eseguibile all'avvio: dopo l'aggiornamento `current_exe` può indicare il file
/// rinominato (Windows) o cancellato (Linux, «… (deleted)»).
static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();

fn exe() -> Option<&'static Path> {
    EXE.get_or_init(|| std::env::current_exe().ok()).as_deref()
}

fn set_status(s: Status) {
    *DISMISSED.write() = false;
    *STATUS.write() = s;
}

/// Gli aggiornamenti automatici sono attivi in questa build.
pub fn enabled() -> bool {
    match std::env::var("FAX_UPDATE").ok().as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => !cfg!(debug_assertions),
    }
}

/// Avvia il controllo periodico. Da chiamare una volta, dentro il runtime di Dioxus.
pub fn start() {
    let _ = exe();
    cleanup();
    if !enabled() {
        return;
    }
    spawn(async move {
        // Timer nativo: un `setTimeout` della WebView può restare fermo per ore quando la
        // finestra è ridotta a icona o coperta (WebView2 rallenta le pagine nascoste).
        sleep_ms(FIRST_CHECK_MS).await;
        loop {
            if run_check().await {
                return;
            }
            sleep_ms(CHECK_EVERY_MS).await;
        }
    });
}

async fn sleep_ms(ms: u32) {
    matrix_sdk::sleep::sleep(std::time::Duration::from_millis(ms.into())).await;
}

/// Controllo chiesto dall'utente (Impostazioni → Versione). Se un aggiornamento è già
/// stato trovato, rimostra il banner invece di riscaricarlo.
pub async fn check_now() {
    if !matches!(*STATUS.read(), Status::Idle | Status::Failed { .. }) {
        *DISMISSED.write() = false;
        *CHECK.write() = Check::Found;
        return;
    }
    run_check().await;
}

/// Un controllo con l'esito in [`CHECK`]. `true` quando non c'è più niente da controllare.
async fn run_check() -> bool {
    if *CHECK.peek() == Check::Running {
        return false;
    }
    *CHECK.write() = Check::Running;
    let (result, done) = match check().await {
        Ok(Outcome::UpToDate) => (Check::UpToDate, false),
        Ok(Outcome::Found) => (Check::Found, true),
        Ok(Outcome::Unsupported(msg)) => (Check::Error(msg), true),
        Err(e) => {
            tracing::warn!("aggiornamento: {e:#}");
            (Check::Error(format!("{e:#}")), false)
        }
    };
    *CHECK.write() = result;
    done
}

/// Toglie i resti di un aggiornamento precedente.
fn cleanup() {
    #[cfg(target_os = "windows")]
    if let Some(exe) = exe() {
        let _ = std::fs::remove_file(old_exe(exe));
    }
}

// ---------------------------------------------------------------- release

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// Manifesto firmato della release e sua firma minisign.
const MANIFEST: &str = "release.json";
const SIGNATURE: &str = "release.json.minisig";
/// Chiavi pubbliche accettate (attiva e di riserva), una per riga.
const KEYS: &str = include_str!("../release-keys.txt");
/// Il manifesto e la firma sono piccoli: oltre questa misura non si leggono.
const MAX_MANIFEST: usize = 256 * 1024;

#[derive(Deserialize, Debug)]
struct Manifest {
    version: String,
    files: Vec<Package>,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
struct Package {
    name: String,
    size: u64,
    /// SHA-256 esadecimale.
    sha256: String,
}

/// Controlla la firma del manifesto con le chiavi date e che sia quello di `version`.
fn verify_manifest(
    keys: &str,
    manifest: &[u8],
    signature: &str,
    version: &str,
) -> anyhow::Result<Manifest> {
    let keys: Vec<_> = keys
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| minisign_verify::PublicKey::from_base64(l).ok())
        .collect();
    if keys.is_empty() {
        bail!("questa versione dell'app non contiene le chiavi per verificare gli aggiornamenti");
    }
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| anyhow!("firma della release illeggibile: {e}"))?;
    if !keys.iter().any(|k| k.verify(manifest, &sig, false).is_ok()) {
        bail!("la firma della release {version} non è valida: aggiornamento rifiutato");
    }
    let m: Manifest = serde_json::from_slice(manifest).context("manifesto della release")?;
    if m.version != version {
        bail!(
            "il manifesto firmato è della versione {}, non della {version}: aggiornamento rifiutato",
            m.version
        );
    }
    Ok(m)
}

/// Scarica e verifica il manifesto della release `version`.
async fn manifest(assets: &[Asset], version: &str) -> anyhow::Result<Manifest> {
    let find = |name: &str| {
        assets
            .iter()
            .find(|a| a.name == name)
            .with_context(|| format!("la versione {version} non è firmata (manca {name})"))
    };
    let (json, sig) = (find(MANIFEST)?, find(SIGNATURE)?);
    let json = fetch_small(&json.browser_download_url).await?;
    let sig = fetch_small(&sig.browser_download_url).await?;
    let sig = String::from_utf8(sig).context("firma della release")?;
    verify_manifest(KEYS, &json, &sig, version)
}

async fn fetch_small(url: &str) -> anyhow::Result<Vec<u8>> {
    use futures::StreamExt;
    let mut body = crate::api::http_client()
        .get(url)
        .header("User-Agent", "fax-machine-updater")
        .send()
        .await?
        .error_for_status()?
        .bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = body.next().await {
        out.extend_from_slice(&chunk?);
        if out.len() > MAX_MANIFEST {
            bail!("manifesto della release troppo grande");
        }
    }
    Ok(out)
}

/// `1.2.3` (anche con la `v` davanti) → `[1, 2, 3]`. Niente pre-release.
pub fn parse_version(v: &str) -> Option<Vec<u64>> {
    let v = v.trim().trim_start_matches('v');
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// `a` è più recente di `b` (confronto numerico per componente: 0.1.10 > 0.1.9).
pub fn newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(mut a), Some(mut b)) => {
            let n = a.len().max(b.len());
            a.resize(n, 0);
            b.resize(n, 0);
            a > b
        }
        _ => false,
    }
}

async fn latest() -> anyhow::Result<Option<(String, Vec<Asset>)>> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let releases: Vec<Release> = crate::api::http_client()
        .get(&url)
        .header("User-Agent", "fax-machine-updater")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let best = releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease && parse_version(&r.tag_name).is_some())
        .reduce(|a, b| {
            if newer(&b.tag_name, &a.tag_name) {
                b
            } else {
                a
            }
        });
    Ok(best.map(|r| (r.tag_name.trim_start_matches('v').to_string(), r.assets)))
}

enum Outcome {
    UpToDate,
    /// Aggiornamento installato o in attesa dell'utente.
    Found,
    /// C'è una versione nuova ma questa installazione non si aggiorna da sola.
    Unsupported(String),
}

/// Controlla e, se serve, aggiorna.
async fn check() -> anyhow::Result<Outcome> {
    let Some((version, assets)) = latest().await? else {
        return Ok(Outcome::UpToDate);
    };
    if !newer(&version, CURRENT) {
        return Ok(Outcome::UpToDate);
    }
    let Some(target) = Target::detect() else {
        return Ok(Outcome::Unsupported(format!(
            "La versione {version} è disponibile, ma questa installazione non si aggiorna da sola: scaricala dalla pagina delle release."
        )));
    };
    let Some(asset) = assets.iter().find(|a| target.wants(&a.name)).cloned() else {
        bail!("la versione {version} non ha un pacchetto per questa piattaforma");
    };
    let pkg = manifest(&assets, &version)
        .await?
        .files
        .into_iter()
        .find(|p| p.name == asset.name)
        .with_context(|| format!("{} non è nel manifesto firmato", asset.name))?;
    tracing::info!("aggiornamento {CURRENT} → {version}: {}", asset.name);
    if let Err(e) = target.install(&version, &asset, &pkg).await {
        set_status(Status::Failed {
            version,
            error: format!("{e:#}"),
        });
        return Err(e);
    }
    Ok(Outcome::Found)
}

// ---------------------------------------------------------------- download

/// SHA-256 di un file, in esadecimale minuscolo.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn sha256_file(path: &Path) -> anyhow::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Il file è ancora quello del manifesto: si ricontrolla subito prima di installarlo, perché
/// tra il download e il clic dell'utente possono passare ore.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn recheck(path: &Path, sha256: &str) -> anyhow::Result<()> {
    if !sha256_file(path)?.eq_ignore_ascii_case(sha256) {
        bail!("il pacchetto scaricato è cambiato: aggiornamento rifiutato");
    }
    Ok(())
}

/// Scarica `asset` in `dest`, controllando dimensione e SHA-256 del manifesto firmato.
#[cfg_attr(target_os = "android", allow(dead_code))]
async fn download(asset: &Asset, pkg: &Package, dest: &Path) -> anyhow::Result<()> {
    use futures::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    let part = dest.with_extension("part");
    let resp = crate::api::http_client()
        .get(&asset.browser_download_url)
        .header("User-Agent", "fax-machine-updater")
        .send()
        .await?
        .error_for_status()?;
    let mut file =
        std::fs::File::create(&part).with_context(|| format!("creazione di {}", part.display()))?;
    let mut hash = Sha256::new();
    let mut len = 0u64;
    let mut body = resp.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        hash.update(&chunk);
        len += chunk.len() as u64;
        file.write_all(&chunk)?;
        if len > pkg.size {
            break; // più grande del dichiarato: inutile scaricare il resto
        }
    }
    file.sync_all()?;
    drop(file);
    let check = || -> anyhow::Result<()> {
        if len != pkg.size {
            bail!("dimensione del pacchetto diversa da quella firmata");
        }
        let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if !got.eq_ignore_ascii_case(&pkg.sha256) {
            bail!("SHA-256 diverso da quello firmato");
        }
        Ok(())
    };
    if let Err(e) = check() {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, dest)?;
    Ok(())
}

/// Cartella per i download, dentro la cache dell'utente. Non la cartella temporanea: su
/// Linux è condivisa, e un altro utente potrebbe crearla prima e sostituire il pacchetto che
/// poi si installa come root.
#[cfg(not(target_os = "android"))]
fn download_dir() -> anyhow::Result<PathBuf> {
    let dir = directories::ProjectDirs::from("it", "faxmachine", "fax-machine")
        .context("cartella della cache dell'utente")?
        .cache_dir()
        .join("update");
    private_dir(&dir)?;
    Ok(dir)
}

/// Crea `dir` accessibile solo all'utente (0700), e rifiuta un link messo al suo posto.
#[cfg(not(target_os = "android"))]
fn private_dir(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        bail!("{} non è una cartella", dir.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Esegue `f` in un thread a parte (installer e comandi bloccano per secondi).
#[cfg_attr(target_os = "android", allow(dead_code))]
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> anyhow::Result<T> {
    let (tx, rx) = futures::channel::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| anyhow!("thread interrotto"))
}

/// Si può scrivere in `dir` (prova con un file vuoto).
#[cfg_attr(target_os = "android", allow(dead_code))]
fn writable(dir: &Path) -> bool {
    let probe = dir.join(".fax-machine-write-test");
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

// ---------------------------------------------------------------- piattaforme

enum Target {
    #[cfg(target_os = "windows")]
    Windows(PathBuf),
    #[cfg(target_os = "linux")]
    AppImage(PathBuf),
    #[cfg(target_os = "linux")]
    Deb,
    #[cfg(target_os = "macos")]
    MacApp(PathBuf),
    #[cfg(target_os = "android")]
    Android,
}

impl Target {
    fn detect() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            if cfg!(target_arch = "x86_64") {
                return exe().map(|p| Target::Windows(p.to_path_buf()));
            }
            None
        }
        #[cfg(target_os = "linux")]
        {
            if !cfg!(target_arch = "x86_64") {
                return None;
            }
            if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from) {
                return Some(Target::AppImage(p));
            }
            let from_deb = exe().is_some_and(|p| p.starts_with("/usr"))
                && Path::new("/var/lib/dpkg/info/fax-machine.list").exists();
            from_deb.then_some(Target::Deb)
        }
        #[cfg(target_os = "macos")]
        {
            if !cfg!(target_arch = "aarch64") {
                return None; // la release ha solo il bundle per Apple Silicon
            }
            let bundle = exe()?
                .ancestors()
                .find(|p| p.extension().is_some_and(|e| e == "app"))?;
            Some(Target::MacApp(bundle.to_path_buf()))
        }
        #[cfg(target_os = "android")]
        {
            Some(Target::Android)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "linux",
            target_os = "macos",
            target_os = "android"
        )))]
        {
            None
        }
    }

    /// Nome dell'allegato della release per questa installazione.
    fn wants(&self, name: &str) -> bool {
        match self {
            #[cfg(target_os = "windows")]
            Target::Windows(_) => name.ends_with("_x64-setup.exe"),
            #[cfg(target_os = "linux")]
            Target::AppImage(_) => name.ends_with("_x86_64.AppImage"),
            #[cfg(target_os = "linux")]
            Target::Deb => name.ends_with("_amd64.deb"),
            #[cfg(target_os = "macos")]
            Target::MacApp(_) => name.ends_with("-macos.app.zip"),
            #[cfg(target_os = "android")]
            Target::Android => name.ends_with(".apk"),
        }
    }

    #[cfg_attr(target_os = "android", allow(unused_variables))]
    async fn install(&self, version: &str, asset: &Asset, pkg: &Package) -> anyhow::Result<()> {
        let version = version.to_string();
        match self {
            #[cfg(target_os = "windows")]
            Target::Windows(exe) => {
                set_status(Status::Installing {
                    version: version.clone(),
                });
                let setup = download_dir()?.join(&asset.name);
                download(asset, pkg, &setup).await?;
                let dir = exe
                    .parent()
                    .context("cartella dell'eseguibile")?
                    .to_path_buf();
                if !writable(&dir) {
                    *PENDING.lock().unwrap() = Some(Pending::Installer(setup, pkg.sha256.clone()));
                    set_status(Status::Available { version });
                    return Ok(());
                }
                let exe = exe.clone();
                blocking(move || windows_install(&exe, &dir, &setup)).await??;
                set_status(Status::Installed { version });
            }
            #[cfg(target_os = "linux")]
            Target::AppImage(path) => {
                let dir = path.parent().context("cartella dell'AppImage")?;
                if !writable(dir) {
                    bail!("la cartella di {} non è scrivibile", path.display());
                }
                set_status(Status::Installing {
                    version: version.clone(),
                });
                let tmp = dir.join(format!(".{}.update", asset.name));
                download(asset, pkg, &tmp).await?;
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
                std::fs::rename(&tmp, path)?;
                set_status(Status::Installed { version });
            }
            #[cfg(target_os = "linux")]
            Target::Deb => {
                let deb = download_dir()?.join(&asset.name);
                download(asset, pkg, &deb).await?;
                *PENDING.lock().unwrap() = Some(Pending::Deb(deb, pkg.sha256.clone()));
                set_status(Status::Available { version });
            }
            #[cfg(target_os = "macos")]
            Target::MacApp(bundle) => {
                set_status(Status::Installing {
                    version: version.clone(),
                });
                let zip = download_dir()?.join(&asset.name);
                download(asset, pkg, &zip).await?;
                let bundle = bundle.clone();
                blocking(move || mac_stage(&bundle, &zip)).await??;
                set_status(Status::Installed { version });
            }
            #[cfg(target_os = "android")]
            Target::Android => {
                *PENDING.lock().unwrap() =
                    Some(Pending::OpenUrl(asset.browser_download_url.clone()));
                set_status(Status::Available { version });
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn old_exe(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Installer NSIS in silenzio sopra l'installazione in uso. L'eseguibile in esecuzione non
/// si può sovrascrivere ma si può rinominare: lo si sposta in `.old` (cancellato al
/// prossimo avvio) e, se l'installer fallisce, lo si rimette a posto.
#[cfg(target_os = "windows")]
fn windows_install(exe: &Path, dir: &Path, setup: &Path) -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    let old = old_exe(exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).context("rinomina dell'eseguibile in uso")?;
    // `/D=` va per ultimo e senza virgolette, anche con gli spazi nel percorso.
    let status = std::process::Command::new(setup)
        .arg("/S")
        .raw_arg(format!("/D={}", dir.display()))
        .status();
    let ok = matches!(&status, Ok(s) if s.success()) && exe.exists();
    if !ok {
        if !exe.exists() {
            let _ = std::fs::rename(&old, exe);
        }
        bail!("installer non riuscito ({status:?})");
    }
    let _ = std::fs::remove_file(setup);
    Ok(())
}

/// Estrae il bundle nuovo accanto a quello in uso e lascia uno script che li scambia
/// appena l'app si chiude (e la riapre se esiste il file `relaunch`).
#[cfg(target_os = "macos")]
fn mac_stage(bundle: &Path, zip: &Path) -> anyhow::Result<()> {
    let parent = bundle.parent().context("cartella del bundle")?;
    if !writable(parent) {
        bail!("la cartella {} non è scrivibile", parent.display());
    }
    let stage = parent.join(".fax-machine-update");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage)?;
    let st = std::process::Command::new("ditto")
        .arg("-x")
        .arg("-k")
        .arg(zip)
        .arg(&stage)
        .status()?;
    if !st.success() {
        bail!("estrazione dello zip non riuscita");
    }
    let new_app = std::fs::read_dir(&stage)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .context("nessun .app nello zip")?;
    let _ = std::fs::remove_file(zip);
    let script = r#"
while kill -0 "$PID" 2>/dev/null; do sleep 1; done
rm -rf "$STAGE/old.app"
mv "$APP" "$STAGE/old.app" && mv "$NEW" "$APP" || mv "$STAGE/old.app" "$APP"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null
relaunch=0; [ -f "$STAGE/relaunch" ] && relaunch=1
rm -rf "$STAGE"
[ $relaunch = 1 ] && open "$APP"
"#;
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .env("PID", std::process::id().to_string())
        .env("STAGE", &stage)
        .env("APP", bundle)
        .env("NEW", &new_app)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

// ---------------------------------------------------------------- azioni del banner

/// Installa l'aggiornamento che aspettava il consenso dell'utente.
#[cfg_attr(target_os = "android", allow(unused_variables))]
pub async fn install_pending() {
    let Status::Available { version } = STATUS.read().clone() else {
        return;
    };
    let Some(p) = PENDING.lock().unwrap().take() else {
        return;
    };
    match p {
        #[cfg(target_os = "linux")]
        Pending::Deb(deb, sha256) => {
            set_status(Status::Installing {
                version: version.clone(),
            });
            let res = blocking(move || {
                recheck(&deb, &sha256).map_err(std::io::Error::other)?;
                std::process::Command::new("pkexec")
                    .args(["apt-get", "install", "-y", "--allow-downgrades"])
                    .arg(&deb)
                    .status()
            })
            .await;
            match res {
                Ok(Ok(s)) if s.success() => set_status(Status::Installed { version }),
                other => {
                    let error = match other {
                        Ok(Ok(s)) => format!("apt-get è uscito con {s}"),
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    };
                    set_status(Status::Failed { version, error });
                }
            }
        }
        #[cfg(target_os = "windows")]
        Pending::Installer(setup, sha256) => {
            // Installazione per tutto il sistema: installer normale (chiede i permessi),
            // e l'app si chiude per non tenere bloccati i file.
            let run = recheck(&setup, &sha256)
                .and_then(|()| Ok(std::process::Command::new(&setup).spawn()?));
            match run {
                Ok(_) => quit(),
                Err(e) => set_status(Status::Failed {
                    version,
                    error: e.to_string(),
                }),
            }
        }
        #[cfg(target_os = "android")]
        Pending::OpenUrl(url) => {
            crate::ui::files::open_url(&url);
            *DISMISSED.write() = true;
        }
    }
}

/// Riavvia l'app sulla versione installata.
pub fn restart() {
    #[cfg(target_os = "macos")]
    {
        // Lo script di `mac_stage` scambia i bundle alla chiusura e riapre l'app.
        if let Some(bundle) = exe().and_then(|e| {
            e.ancestors()
                .find(|p| p.extension().is_some_and(|x| x == "app"))
        }) {
            if let Some(parent) = bundle.parent() {
                let _ = std::fs::write(parent.join(".fax-machine-update/relaunch"), b"");
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let target = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .or_else(|| exe().map(Path::to_path_buf));
        if let Some(t) = target {
            let mut cmd = std::process::Command::new(t);
            cmd.stdin(std::process::Stdio::null());
            if let Err(e) = cmd.spawn() {
                tracing::warn!("riavvio: {e}");
                return;
            }
        }
    }
    quit();
}

#[cfg_attr(target_os = "android", allow(dead_code))]
fn quit() {
    std::process::exit(0);
}

/// Banner dell'aggiornamento (in basso, come i toast).
#[component]
pub fn Banner() -> Element {
    let status = STATUS.read().clone();
    if *DISMISSED.read() {
        return rsx! {};
    }
    let (title, text, busy) = match &status {
        Status::Idle => return rsx! {},
        Status::Available { version } => (
            format!("Fax Machine {version} disponibile"),
            if cfg!(target_os = "android") {
                "Scarica il nuovo APK e confermane l'installazione.".to_string()
            } else {
                "L'installazione chiede i permessi di amministratore.".to_string()
            },
            false,
        ),
        Status::Installing { version } => (
            format!("Aggiornamento a Fax Machine {version}…"),
            "Download e installazione in corso.".to_string(),
            true,
        ),
        Status::Installed { version } => (
            format!("Fax Machine {version} installata"),
            "Riavvia l'app per usare la nuova versione.".to_string(),
            false,
        ),
        Status::Failed { version, error } => (
            format!("Aggiornamento a {version} non riuscito"),
            error.clone(),
            false,
        ),
    };
    let icon: &'static str = if busy { "loader" } else { "download" };
    let available = matches!(status, Status::Available { .. });
    let installed = matches!(status, Status::Installed { .. });
    rsx! {
        div { class: "toast update-toast", role: "status",
            span { class: "toast-icon",
                crate::ui::icons::Icon { name: icon, class: if busy { "spin" } else { "" } }
            }
            div { class: "toast-body",
                strong { "{title}" }
                span { "{text}" }
                if available || installed {
                    div { class: "update-actions",
                        if available {
                            button { class: "btn primary sm",
                                onclick: move |_| { spawn(install_pending()); },
                                if cfg!(target_os = "android") { "Scarica" } else { "Installa" }
                            }
                        }
                        if installed {
                            button { class: "btn primary sm", onclick: move |_| restart(), "Riavvia ora" }
                        }
                        button { class: "btn ghost sm", onclick: move |_| *DISMISSED.write() = true, "Più tardi" }
                    }
                }
            }
            if !busy {
                button { class: "icon-btn ghost sm", title: "Chiudi",
                    onclick: move |_| *DISMISSED.write() = true,
                    crate::ui::icons::Icon { name: "x" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEYS: &str = include_str!("../testdata/release-keys.txt");
    const TEST_MANIFEST: &[u8] = include_bytes!("../testdata/release.json");
    const TEST_SIG: &str = include_str!("../testdata/release.json.minisig");
    const OTHER_SIG: &str = include_str!("../testdata/release-other-key.minisig");

    /// Una chiave scritta male verrebbe ignorata in silenzio, e l'app non si aggiornerebbe più.
    #[test]
    fn chiavi_di_release_leggibili() {
        let keys: Vec<_> = KEYS
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert_eq!(keys.len(), 2, "attiva e di riserva");
        assert_ne!(keys[0], keys[1]);
        for k in keys {
            assert!(minisign_verify::PublicKey::from_base64(k).is_ok(), "{k}");
        }
    }

    #[test]
    fn manifesto_valido() {
        let m = verify_manifest(TEST_KEYS, TEST_MANIFEST, TEST_SIG, "9.9.9").unwrap();
        assert_eq!(m.files[0].name, "fax-machine_9.9.9_amd64.deb");
        // Vale anche se la chiave giusta è la seconda (quella di riserva).
        let two = format!(
            "{}\n{TEST_KEYS}",
            "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3"
        );
        assert!(verify_manifest(&two, TEST_MANIFEST, TEST_SIG, "9.9.9").is_ok());
    }

    #[test]
    fn manifesto_rifiutato() {
        let err = |keys: &str, m: &[u8], sig: &str, v: &str| {
            verify_manifest(keys, m, sig, v).unwrap_err().to_string()
        };
        assert!(err(TEST_KEYS, TEST_MANIFEST, OTHER_SIG, "9.9.9").contains("non è valida"));
        let mut altered = TEST_MANIFEST.to_vec();
        let i = altered.iter().position(|b| *b == b'9').unwrap();
        altered[i] = b'8';
        assert!(err(TEST_KEYS, &altered, TEST_SIG, "9.9.9").contains("non è valida"));
        // Manifesto autentico ma di un'altra versione: un pacchetto vecchio riproposto.
        assert!(err(TEST_KEYS, TEST_MANIFEST, TEST_SIG, "10.0.0").contains("9.9.9"));
        assert!(err("# nessuna chiave", TEST_MANIFEST, TEST_SIG, "9.9.9").contains("chiavi"));
        assert!(err(TEST_KEYS, TEST_MANIFEST, "", "9.9.9").contains("illeggibile"));
    }

    #[cfg(unix)]
    #[test]
    fn pacchetto_ricontrollato_e_cartella_privata() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("fax-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let want = verify_manifest(TEST_KEYS, TEST_MANIFEST, TEST_SIG, "9.9.9").unwrap();
        let f = dir.join("p.deb");
        std::fs::write(&f, "pacchetto di prova\n").unwrap();
        assert!(recheck(&f, &want.files[0].sha256).is_ok());
        std::fs::write(&f, "pacchetto scambiato").unwrap();
        assert!(recheck(&f, &want.files[0].sha256).is_err());
        let link = dir.join("link");
        std::os::unix::fs::symlink("/tmp", &link).unwrap();
        assert!(private_dir(&link).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn confronto_versioni() {
        assert!(newer("0.1.10", "0.1.9"));
        assert!(newer("v0.2.0", "0.1.99"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.1", "0.1.9"));
        assert!(!newer("0.1.9", "0.1.9"));
        assert!(!newer("0.1.9", "0.1.9.0"));
        assert!(!newer("0.1.x", "0.1.0"));
        assert_eq!(parse_version("v1.2.3"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version(""), None);
    }
}
