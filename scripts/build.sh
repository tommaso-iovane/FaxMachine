#!/usr/bin/env bash
# Build dei client Fax Machine per tutte le piattaforme.
#
# Uso:
#   scripts/build.sh                    # menu interattivo
#   scripts/build.sh all                # tutte le piattaforme possibili da questo host
#   scripts/build.sh linux android      # una o più piattaforme
#   scripts/build.sh --debug web        # build di debug (default: release)
#
# Piattaforme: all, linux, windows, mac, android, ios, web
# I pacchetti finiscono in dist/<piattaforma>/. Con «web» il sito si copia anche in
# deploy/web/, da dove lo serve Caddy.

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="$ROOT/crates/app"
DIST="$ROOT/dist"
PLATFORMS=(linux windows mac android ios web)
PROFILE_FLAG="--release"
# ABI dell'APK Android: telefoni ARM a 64 bit e x86_64 per l'emulatore. Niente armv7:
# dioxus 0.7 (manganis) rifiuta i target Android a 32 bit con un compile_error.
# Si può restringere, es. ANDROID_TARGETS="aarch64-linux-android" scripts/build.sh android
read -ra ANDROID_TARGETS <<<"${ANDROID_TARGETS:-aarch64-linux-android x86_64-linux-android}"

# ---------------------------------------------------------------- output

if [[ -t 1 ]]; then
  B=$'\e[1m'; R=$'\e[31m'; G=$'\e[32m'; Y=$'\e[33m'; C=$'\e[36m'; N=$'\e[0m'
else
  B=""; R=""; G=""; Y=""; C=""; N=""
fi
info() { printf '%s==>%s %s\n' "$C$B" "$N" "$*"; }
warn() { printf '%s!!%s  %s\n' "$Y$B" "$N" "$*" >&2; }
err()  { printf '%sxx%s  %s\n' "$R$B" "$N" "$*" >&2; }

usage() {
  sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

# ---------------------------------------------------------------- host

case "$(uname -s)" in
  Linux*)                HOST=linux ;;
  Darwin*)               HOST=mac ;;
  MINGW*|MSYS*|CYGWIN*)  HOST=windows ;;
  *)                     HOST=unknown ;;
esac

have() { command -v "$1" >/dev/null 2>&1; }

# Aggiunge i target rustup mancanti (operazione innocua e idempotente).
ensure_targets() {
  have rustup || return 0
  local installed missing=()
  installed="$(rustup target list --installed)"
  for t in "$@"; do
    grep -qx "$t" <<<"$installed" || missing+=("$t")
  done
  if ((${#missing[@]})); then
    info "Installo i target rust: ${missing[*]}"
    rustup target add "${missing[@]}" || return 1
  fi
}

# ---------------------------------------------------------------- prerequisiti
# Ogni check_<piattaforma> stampa il motivo e restituisce 1 se la build non è possibile.

check_dx() {
  if ! have dx; then
    err "dx (dioxus-cli) non trovato: cargo install dioxus-cli --version <versione di dioxus nel Cargo.lock> --locked"
    exit 1
  fi
  local want got
  want="$(grep -A1 '^name = "dioxus"$' "$ROOT/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)"
  got="$(dx --version | awk '{print $2}')"
  if [[ -n "$want" && "$want" != "$got" ]]; then
    err "dx $got non coincide con dioxus $want nel Cargo.lock"
    err "installa la versione giusta: cargo binstall dioxus-cli@$want --force"
    exit 1
  fi
}

check_linux() {
  [[ $HOST == linux ]] || { warn "linux: si compila solo da un host Linux"; return 1; }
  local miss=()
  for pc in gtk+-3.0 webkit2gtk-4.1 openssl; do
    pkg-config --exists "$pc" 2>/dev/null || miss+=("$pc")
  done
  if ((${#miss[@]})); then
    warn "linux: mancano le librerie di sviluppo (${miss[*]})"
    warn "       sudo apt install libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev libssl-dev"
    return 1
  fi
}

check_windows() {
  case $HOST in
    windows) return 0 ;;
    linux|mac)
      # Cross-compilazione con mingw: produce l'installer NSIS (serve makensis).
      have x86_64-w64-mingw32-gcc || { warn "windows: serve mingw-w64 (x86_64-w64-mingw32-gcc) per la cross-compilazione"; return 1; }
      have makensis || { warn "windows: serve makensis (pacchetto nsis) per l'installer"; return 1; }
      ensure_targets x86_64-pc-windows-gnu || return 1
      # dx scarica NSIS per Windows (solo makensis.exe) e poi cerca un `makensis` nativo nella
      # stessa cartella: ci mettiamo quello di sistema, così dx salta anche il download.
      local nsis_dir="${XDG_DATA_HOME:-$HOME/.local/share}/.dx/tools/nsis-3.11"
      [[ $HOST == mac ]] && nsis_dir="$HOME/Library/Application Support/.dx/tools/nsis-3.11"
      mkdir -p "$nsis_dir" && ln -sf "$(command -v makensis)" "$nsis_dir/makensis"
      ;;
    *) warn "windows: host non supportato"; return 1 ;;
  esac
}

check_mac() {
  [[ $HOST == mac ]] || { warn "mac: si compila solo da macOS (serve Xcode)"; return 1; }
  have xcrun || { warn "mac: serve Xcode / Command Line Tools"; return 1; }
}

check_ios() {
  [[ $HOST == mac ]] || { warn "ios: si compila solo da macOS (serve Xcode)"; return 1; }
  have xcrun && xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1 \
    || { warn "ios: serve Xcode con l'SDK iOS"; return 1; }
  ensure_targets aarch64-apple-ios
}

check_android() {
  local sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
  [[ -n "$sdk" && -d "$sdk" ]] || { warn "android: imposta ANDROID_HOME sulla cartella dell'Android SDK"; return 1; }
  if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    local ndk
    ndk="$(ls -d "$sdk"/ndk/*/ 2>/dev/null | sort -V | tail -1)"
    [[ -n "$ndk" ]] || { warn "android: NDK non trovato in $sdk/ndk (installalo da sdkmanager \"ndk;<versione>\")"; return 1; }
    export ANDROID_NDK_HOME="${ndk%/}"
    info "android: uso l'NDK $ANDROID_NDK_HOME"
  fi
  have java || { warn "android: serve un JDK (java) per Gradle"; return 1; }
  ensure_targets "${ANDROID_TARGETS[@]}"
}

check_web() {
  ensure_targets wasm32-unknown-unknown
}

# ---------------------------------------------------------------- build

# dx attiva da solo la feature del crate che abilita dioxus/<renderer> (web, desktop, mobile).
run_dx() {
  local out="$1"; shift
  info "dx bundle $* $PROFILE_FLAG --out-dir $out"
  # In CI `--verbose`: senza, dx dice solo «cargo build finished with errors» e nasconde
  # gli errori del compilatore.
  (cd "$APP_DIR" && dx bundle "$@" $PROFILE_FLAG --locked --out-dir "$out" ${CI:+--verbose})
}

# Un pacchetto per volta: se un formato fallisce (es. AppImage) gli altri restano.
# Dopo il primo la compilazione è già in cache, quindi i successivi sono rapidi.
# Uso: bundle_each <cartella> "<tipi di pacchetto>" <argomenti dx...>
bundle_each() {
  local out="$1" types="$2"; shift 2
  rm -rf "$out"; mkdir -p "$out"
  local ok=0 failed=()
  for t in $types; do
    if run_dx "$out" "$@" --package-types "$t"; then ok=1; else failed+=("$t"); fi
  done
  ((${#failed[@]} == 0)) && return 0
  warn "pacchetti non riusciti: ${failed[*]}"
  ((ok)) && return 2   # parziale
  return 1
}

build_linux() {
  local out="$DIST/linux" rc deb img
  bundle_each "$out" "deb appimage" --platform linux
  rc=$?
  # Un pacchetto che non si riesce a sistemare si toglie: un .deb senza dipendenze o un
  # AppImage con la WebKit inclusa si installano ma non partono.
  deb="$(find "$out" -maxdepth 3 -type f -name '*.deb' | head -1)"
  if [[ -n $deb ]] && ! deb_add_shlibdeps "$deb"; then
    err "deb: dipendenze non calcolate, .deb tolto"
    rm -f "$deb"
  fi
  img="$(find "$out" -maxdepth 3 -type f -name '*.AppImage' | head -1)"
  if [[ -n $img ]]; then
    info "AppImage: tolgo GLib, GTK e WebKitGTK incluse (si usano quelle di sistema)"
    if ! slim_appimage "$img"; then
      err "appimage: alleggerimento non riuscito, AppImage tolto"
      rm -f "$img"
    fi
  fi
  deb="$(find "$out" -maxdepth 3 -type f -name '*.deb' | head -1)"
  img="$(find "$out" -maxdepth 3 -type f -name '*.AppImage' | head -1)"
  [[ -n $deb && -n $img ]] && return $rc
  [[ -n $deb || -n $img ]] && return 2   # parziale
  return 1
}

# .deb con tutte le dipendenze. dx scrive in Depends solo `[bundle.deb] depends` di
# Dioxus.toml, senza le librerie collegate al binario: il .deb 0.2.3 si installava ma non
# partiva senza libxdo3. `dpkg-shlibdeps` le ricava dal binario, con la versione minima
# della distro di build (glibc compresa), e si mettono davanti a quelle di Dioxus.toml (le
# librerie aperte a runtime, che non vede). Così `apt install ./*.deb`, App Center e
# l'aggiornamento automatico (`apt-get install`) installano tutto.
deb_add_shlibdeps() {
  local deb="$1" work f bins=() shl deps all
  if ! have dpkg-deb || ! have dpkg-shlibdeps; then
    err "deb: servono dpkg-deb e dpkg-shlibdeps (pacchetto dpkg-dev)"
    return 1
  fi
  work="$(mktemp -d)"
  dpkg-deb -R "$deb" "$work/root" || { rm -rf "$work"; return 1; }
  for f in "$work/root/usr/bin"/*; do
    [[ -f $f ]] && file -b "$f" | grep -q '^ELF' && bins+=("-e$f")
  done
  ((${#bins[@]})) || { err "deb: nessun eseguibile in usr/bin"; rm -rf "$work"; return 1; }
  # dpkg-shlibdeps vuole un debian/control nella cartella corrente, anche vuoto.
  mkdir -p "$work/src/debian" && : > "$work/src/debian/control"
  if ! shl="$(cd "$work/src" && dpkg-shlibdeps -O "${bins[@]}" 2>"$work/err")"; then
    err "deb: dpkg-shlibdeps non riuscito:"; cat "$work/err" >&2
    rm -rf "$work"; return 1
  fi
  shl="${shl#shlibs:Depends=}"
  deps="$(sed -n 's/^Depends: //p' "$work/root/DEBIAN/control")"
  all="$shl${deps:+, $deps}"
  awk -v d="$all" '/^Depends:/ { next } { print } /^Architecture:/ { print "Depends: " d }' \
    "$work/root/DEBIAN/control" > "$work/control" && mv "$work/control" "$work/root/DEBIAN/control"
  info "deb: Depends: $all"
  # xz: lo leggono tutte le dpkg supportate (zstd solo da Debian 12 / Ubuntu 21.10).
  if ! dpkg-deb --root-owner-group -Zxz --build "$work/root" "$work/new.deb" >/dev/null; then
    err "deb: dpkg-deb --build non riuscito"
    rm -rf "$work"; return 1
  fi
  mv -f "$work/new.deb" "$deb"
  rm -rf "$work"
}

# AppImage «leggero». dx (linuxdeploy) ci mette GLib, GTK e WebKitGTK della distro di build
# (Ubuntu 22.04), ma non gli helper di WebKit: libwebkit avvia WebKitWebProcess e
# WebKitNetworkProcess dal percorso di sistema scritto al suo interno. Su una distro più
# nuova l'interfaccia (WebKit incluso) e il processo web (WebKit di sistema) hanno versioni
# diverse e la finestra resta bianca; in più la GLib inclusa non carica i moduli GIO/GTK di
# sistema (dconf, gvfs, ibus: «undefined symbol»). Si tolgono tutte le librerie tranne
# quelle che le distro di solito non hanno: l'AppImage usa la WebKitGTK di sistema come il
# .deb.
# L'AppImage non ha una fase d'installazione: al posto del link al binario va
# `crates/app/linux/AppRun`, che all'avvio installa le librerie mancanti con apt (col
# consenso dell'utente). Il runtime in testa al file però parte prima di AppRun: quello di
# dx carica libfuse.so.2, che Ubuntu 22.04+ non installa di serie («AppImages require FUSE
# to run»). Lo si sostituisce col runtime statico ufficiale (AppImage/type2-runtime), che non
# ha dipendenze e usa fusermount3 (pacchetto fuse3, presente nei desktop Debian/Ubuntu).
APPIMAGE_KEEP_LIBS=(libxdo.so.3)
# Release di https://github.com/AppImage/type2-runtime; lo SHA-256 è quello del file firmato
# (firma GPG della chiave «AppImage type 2 runtime», verificata il 2026-12-18).
APPIMAGE_RUNTIME_VERSION=20251108
APPIMAGE_RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

# Scarica (una volta, in target/) e controlla il runtime; stampa il percorso.
appimage_runtime() {
  local rt="$ROOT/target/appimage/runtime-x86_64-$APPIMAGE_RUNTIME_VERSION"
  local url="https://github.com/AppImage/type2-runtime/releases/download/$APPIMAGE_RUNTIME_VERSION/runtime-x86_64"
  if [[ ! -f $rt ]]; then
    mkdir -p "$(dirname "$rt")"
    curl -fsSL -o "$rt.part" "$url" || { err "appimage: download del runtime non riuscito ($url)"; return 1; }
    mv "$rt.part" "$rt"
  fi
  if [[ "$(sha256sum "$rt" | cut -d' ' -f1)" != "$APPIMAGE_RUNTIME_SHA256" ]]; then
    err "appimage: SHA-256 del runtime diverso da quello atteso, file tolto"
    rm -f "$rt"; return 1
  fi
  echo "$rt"
}

slim_appimage() {
  local img="$1" work shoff shentsize shnum off lib name k keep missing runtime
  if ! have unsquashfs || ! have mksquashfs; then
    err "appimage: servono unsquashfs e mksquashfs (pacchetto squashfs-tools)"
    return 1
  fi
  runtime="$(appimage_runtime)" || return 1
  # L'AppImage è il runtime ELF seguito dal filesystem squashfs, che comincia dove finisce la
  # tabella delle sezioni dell'ELF (lo stesso calcolo di `--appimage-offset`).
  shoff="$(od -An -t u8 -j 40 -N 8 "$img" | tr -d ' ')"
  shentsize="$(od -An -t u2 -j 58 -N 2 "$img" | tr -d ' ')"
  shnum="$(od -An -t u2 -j 60 -N 2 "$img" | tr -d ' ')"
  off=$((shoff + shentsize * shnum))
  work="$(mktemp -d)"
  if ! unsquashfs -n -o "$off" -d "$work/AppDir" "$img" >/dev/null; then
    err "appimage: estrazione non riuscita (offset $off)"
    rm -rf "$work"; return 1
  fi

  for lib in "$work/AppDir/usr/lib"/*.so*; do
    [[ -e $lib || -L $lib ]] || continue
    name="$(basename "$lib")" keep=0
    for k in "${APPIMAGE_KEEP_LIBS[@]}"; do [[ $name == "$k" ]] && keep=1; done
    ((keep)) || rm -f "$lib"
  done
  info "appimage: librerie rimaste: $(cd "$work/AppDir/usr/lib" && ls -- *.so* 2>/dev/null | tr '\n' ' ')"
  # Sull'host di build le librerie di sistema ci sono tutte: se ne manca una qui, mancherebbe
  # anche agli utenti.
  missing="$(ldd "$work/AppDir/usr/bin/fax-machine" 2>/dev/null | grep 'not found')"
  if [[ -n $missing ]]; then
    err "appimage: librerie non trovate senza quelle incluse:"; err "$missing"
    rm -rf "$work"; return 1
  fi
  rm -f "$work/AppDir/AppRun"
  install -m 755 "$APP_DIR/linux/AppRun" "$work/AppDir/AppRun" || { rm -rf "$work"; return 1; }

  # Runtime statico + squashfs: il runtime trova il filesystem subito dopo la sua tabella
  # delle sezioni ELF. Compressione gzip, come il filesystem generato da dx.
  cat "$runtime" > "$work/slim.AppImage"
  if ! mksquashfs "$work/AppDir" "$work/fs.squashfs" -comp gzip -all-root -noappend -no-xattrs \
    -no-progress >/dev/null; then
    err "appimage: mksquashfs non riuscito"
    rm -rf "$work"; return 1
  fi
  cat "$work/fs.squashfs" >> "$work/slim.AppImage"
  chmod 755 "$work/slim.AppImage"
  info "appimage: $(du -h "$img" | cut -f1) → $(du -h "$work/slim.AppImage" | cut -f1)"
  mv -f "$work/slim.AppImage" "$img"
  rm -rf "$work"
}

build_mac() {
  write_macos_plist || return 1
  bundle_each "$DIST/mac" "macos dmg" --platform macos
}

# Info.plist del bundle macOS (Dioxus.toml → `[bundle.macos] info_plist_path`). dx lo copia
# così com'è al posto del suo, quindi contiene anche le chiavi che dx metterebbe (con la
# versione di Cargo.toml) più i testi dei permessi: dx non trasforma `[permissions]` nelle
# chiavi NS*UsageDescription, e senza macOS chiude l'app al primo accesso a camera o
# microfono. Build solo arm64, quindi almeno macOS 11.
write_macos_plist() {
  local version plist="$ROOT/target/macos/Info.plist"
  version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
  [[ -n $version ]] || { err "mac: versione non trovata in Cargo.toml"; return 1; }
  mkdir -p "$(dirname "$plist")"
  cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>English</string>
	<key>CFBundleDisplayName</key>
	<string>FaxMachine</string>
	<key>CFBundleExecutable</key>
	<string>fax-machine</string>
	<key>CFBundleIconFile</key>
	<string>FaxMachine.icns</string>
	<key>CFBundleIdentifier</key>
	<string>it.faxmachine.app</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>FaxMachine</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSCameraUsageDescription</key>
	<string>Fax Machine usa la fotocamera nelle videochiamate.</string>
	<key>NSMicrophoneUsageDescription</key>
	<string>Fax Machine usa il microfono nelle chiamate.</string>
</dict>
</plist>
EOF
  info "mac: Info.plist $version → $plist"
}
build_ios()     { bundle_each "$DIST/ios"     "ipa"          --platform ios; }

# Android: un solo APK con tutte le ABI di ANDROID_TARGETS e l'icona del logo.
# dx 0.7 compila una ABI per volta e mette sempre le sue icone: compiliamo ogni target con
# `dx build`, mettiamo da parte le sue jniLibs, poi le riuniamo nel progetto Gradle generato,
# copiamo sopra `crates/app/icons/android/res` e rilanciamo Gradle.
build_android() {
  local out="$DIST/android" stage profile_dir
  rm -rf "$out"; mkdir -p "$out"
  stage="$(mktemp -d)"
  profile_dir=release; [[ -z $PROFILE_FLAG ]] && profile_dir=debug
  local project="$ROOT/target/dx/fax-machine/$profile_dir/android/app"
  local jni="$project/app/src/main/jniLibs"
  local res="$project/app/src/main/res"
  # dx non ripulisce il progetto Gradle: le nostre icone .png di una build precedente
  # resterebbero accanto alle sue .webp e Gradle fallisce con «Duplicate resources».
  drop_icons() {
    rm -f "$res"/mipmap-*/ic_launcher.* "$res"/mipmap-*/ic_launcher_foreground.* \
      "$res"/mipmap-*/ic_launcher_round.* \
      "$res/drawable/ic_launcher_background.xml" "$res/drawable-v24/ic_launcher_foreground.xml"
  }

  local t abi
  for t in "${ANDROID_TARGETS[@]}"; do
    abi="$(android_abi "$t")"
    info "dx build --platform android --target $t $PROFILE_FLAG ($abi)"
    [[ -d $res ]] && drop_icons
    (cd "$APP_DIR" && dx build --platform android --target "$t" $PROFILE_FLAG --locked) \
      || { rm -rf "$stage"; return 1; }
    [[ -f "$jni/$abi/libmain.so" ]] || { err "android: $jni/$abi/libmain.so non trovato"; rm -rf "$stage"; return 1; }
    cp -r "$jni/$abi" "$stage/"
  done

  info "Riunisco le ABI: $(ls "$stage" | tr '\n' ' ')"
  rm -rf "$jni"; mkdir -p "$jni"
  cp -r "$stage"/. "$jni/"
  rm -rf "$stage"

  # In release togliamo i simboli di debug: Gradle li conserva (keepDebugSymbols) e ogni
  # libmain.so passerebbe i 100 MB.
  if [[ -n $PROFILE_FLAG ]]; then
    local strip="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip"
    [[ $HOST == mac ]] && strip="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin/llvm-strip"
    if [[ -x $strip ]]; then
      find "$jni" -name '*.so' -exec "$strip" --strip-unneeded {} \;
    else
      warn "android: llvm-strip non trovato nell'NDK, librerie con i simboli di debug"
    fi
  fi

  # Icona: via quelle predefinite di dx, dentro le nostre.
  drop_icons
  cp -r "$APP_DIR/icons/android/res"/. "$res/"

  # Tema DayNight invece di Light: la WebView (targetSdk ≥ 33) prende
  # `prefers-color-scheme` dal tema dell'Activity, e con `Light` resta sempre chiara.
  sed -i.bak 's/Theme\.AppCompat\.Light\.NoActionBar/Theme.AppCompat.DayNight.NoActionBar/' \
    "$res/values/styles.xml" && rm -f "$res/values/styles.xml.bak"

  # versionCode: il template di dx lo fissa a 1. Lo ricaviamo dalla versione
  # (MAGGIORE*1000000 + MINORE*1000 + PATCH) così Android vede ogni release come più nuova.
  local version code
  version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
  if [[ $version =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    code=$((BASH_REMATCH[1] * 1000000 + BASH_REMATCH[2] * 1000 + BASH_REMATCH[3]))
    sed -i.bak "s/versionCode = [0-9]*/versionCode = $code/" "$project/app/build.gradle.kts" \
      && rm -f "$project/app/build.gradle.kts.bak"
    info "android: versionCode $code"
  else
    warn "android: versione «$version» non nel formato X.Y.Z, versionCode lasciato a 1"
  fi

  # In release `assembleRelease`, cioè un APK non «debuggable»: con quello di debug chi ha il
  # telefono collegato in USB può leggere i dati dell'app. La firma resta la debug.keystore
  # di sempre, altrimenti Android rifiuta l'aggiornamento sopra l'app già installata.
  local task=assembleDebug variant=debug
  local gradle_args=()
  if [[ -n $PROFILE_FLAG ]]; then
    task=assembleRelease variant=release
    # Niente R8: toglie le classi che gli sembrano inutili, comprese quelle chiamate solo da
    # Rust. Il codice Kotlin è poco, non si risparmia quasi niente.
    sed -i.bak 's/isMinifyEnabled = true/isMinifyEnabled = false/' "$project/app/build.gradle.kts" \
      && rm -f "$project/app/build.gradle.kts.bak"
    # Il lint di un progetto generato non serve, e va in crash con i JDK recenti.
    gradle_args=(-x lintVitalRelease)
  fi
  info "gradle $task"
  (cd "$project" && chmod +x gradlew && ./gradlew --quiet "$task" "${gradle_args[@]}") || return 1

  local apk name="fax-machine-${version:-dev}-$variant"
  apk="$(ls "$project/app/build/outputs/apk/$variant"/*.apk 2>/dev/null | head -1)"
  [[ -n $apk ]] || { err "android: APK non trovato in $project/app/build/outputs/apk/$variant"; return 1; }
  if [[ $variant == debug ]]; then
    cp "$apk" "$out/$name.apk"
  elif [[ -n ${ANDROID_UNSIGNED:-} ]]; then
    # In CI la firma la mette un job separato, l'unico che vede la chiave.
    name+="-unsigned"
    cp "$apk" "$out/$name.apk"
  else
    sign_apk "$apk" "$out/$name.apk" || return 1
  fi
  info "APK: $out/$name.apk"
}

# Allinea e firma un APK con la chiave di debug di questo computer.
sign_apk() {
  local sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}" ks="$HOME/.android/debug.keystore" tools tmp rc
  tools="$(ls -d "$sdk"/build-tools/*/ 2>/dev/null | sort -V | tail -1)"
  [[ -x $tools/apksigner && -x $tools/zipalign ]] || { err "android: apksigner e zipalign non trovati in $sdk/build-tools"; return 1; }
  [[ -f $ks ]] || { err "android: manca $ks"; return 1; }
  tmp="$(mktemp -d)"
  "$tools/zipalign" -f -P 16 4 "$1" "$tmp/a.apk" \
    && "$tools/apksigner" sign --ks "$ks" --ks-key-alias androiddebugkey \
      --ks-pass pass:android --key-pass pass:android --out "$2" "$tmp/a.apk"
  rc=$?
  rm -rf "$tmp"
  return $rc
}

android_abi() {
  case "$1" in
    aarch64-*) echo arm64-v8a ;;
    armv7-*)   echo armeabi-v7a ;;
    i686-*)    echo x86 ;;
    x86_64-*)  echo x86_64 ;;
  esac
}

build_windows() {
  if [[ $HOST == windows ]]; then
    # Niente .msi: il modello WiX di dx non installa WebView2, e l'aggiornamento automatico
    # usa solo l'installer NSIS.
    local stamp rc exe
    stamp="$(mktemp)"
    bundle_each "$DIST/windows" "nsis" --platform windows
    rc=$?
    # Il runtime Visual C++ deve essere dentro l'exe (`+crt-static` in .cargo/config.toml):
    # VCRUNTIME140.dll non c'è su un Windows appena installato e l'installer non la porta.
    exe="$(find "$ROOT/target" -name fax-machine.exe -newer "$stamp" -type f 2>/dev/null | head -1)"
    rm -f "$stamp"
    if [[ -z $exe ]]; then
      warn "windows: fax-machine.exe non trovato in target/, runtime C non controllato"
    elif grep -aqF 'VCRUNTIME140.dll' "$exe"; then
      err "windows: $exe importa VCRUNTIME140.dll (+crt-static non applicato?): installer tolto"
      find "$DIST/windows" -name '*.exe' -delete
      return 1
    else
      info "windows: runtime C statico, nessun import di VCRUNTIME140.dll"
    fi
    return $rc
  else
    # dx passa sempre i flag MSVC /SUBSYSTEM e /ENTRY: il wrapper li traduce per mingw.
    CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$ROOT/scripts/mingw-linker.sh" \
      bundle_each "$DIST/windows" "nsis" --platform windows --target x86_64-pc-windows-gnu
  fi
}

build_web() {
  rm -rf "$DIST/web"; mkdir -p "$DIST/web"
  # In release il wasm usa il profilo `wasm-release` (ottimizzato per dimensione, vedi
  # Cargo.toml) e senza simboli di debug: ~10 MB invece di ~18 MB.
  local extra=()
  [[ $PROFILE_FLAG == --release ]] && extra=(--profile wasm-release --debug-symbols false)
  run_dx "$DIST/web" --platform web "${extra[@]}" || return 1
  # Il sito statico finisce in dist/web/public (o direttamente in dist/web).
  local site="$DIST/web/public"
  [[ -f "$site/index.html" ]] || site="$DIST/web"
  if [[ -f "$site/index.html" ]]; then
    info "Copio il sito web in deploy/web/"
    find "$ROOT/deploy/web" -mindepth 1 ! -name .gitkeep -delete
    cp -r "$site"/. "$ROOT/deploy/web/"
  else
    warn "web: index.html non trovato in $DIST/web, deploy/web/ non aggiornato"
  fi
}

# ---------------------------------------------------------------- scelta

choose_interactive() {
  local opts=(all "${PLATFORMS[@]}" esci)
  echo "${B}Quale build vuoi fare?${N} (host: $HOST)"
  local PS3="Scelta (numeri separati da spazi per più piattaforme): "
  local line
  for i in "${!opts[@]}"; do printf '  %d) %s\n' "$((i + 1))" "${opts[$i]}"; done
  read -rp "$PS3" line || exit 1
  SELECTED=()
  for n in $line; do
    [[ $n =~ ^[0-9]+$ ]] && ((n >= 1 && n <= ${#opts[@]})) || { err "scelta non valida: $n"; exit 1; }
    local o="${opts[$((n - 1))]}"
    [[ $o == esci ]] && exit 0
    SELECTED+=("$o")
  done
  ((${#SELECTED[@]})) || { err "nessuna scelta"; exit 1; }
}

SELECTED=()
for a in "$@"; do
  case "$a" in
    -h|--help) usage; exit 0 ;;
    --debug)   PROFILE_FLAG="" ;;
    --release) PROFILE_FLAG="--release" ;;
    macos)     SELECTED+=(mac) ;;
    all|linux|windows|mac|android|ios|web) SELECTED+=("$a") ;;
    *) err "argomento sconosciuto: $a"; usage; exit 1 ;;
  esac
done
((${#SELECTED[@]})) || choose_interactive

# Espande «all» e toglie i doppioni mantenendo l'ordine.
EXPLICIT=()
TARGETS=()
for s in "${SELECTED[@]}"; do
  if [[ $s == all ]]; then TARGETS+=("${PLATFORMS[@]}"); else TARGETS+=("$s"); EXPLICIT+=("$s"); fi
done
mapfile -t TARGETS < <(printf '%s\n' "${TARGETS[@]}" | awk '!seen[$0]++')

# ---------------------------------------------------------------- esecuzione

check_dx
mkdir -p "$DIST"

declare -A RESULT
FAILED=0
for p in "${TARGETS[@]}"; do
  echo
  info "${B}$p${N}"
  if ! "check_$p"; then
    RESULT[$p]="${Y}saltata${N} (prerequisiti mancanti)"
    # Una piattaforma chiesta esplicitamente che non si può fare è un errore; con «all» no.
    [[ " ${EXPLICIT[*]} " == *" $p "* ]] && FAILED=1
    continue
  fi
  start=$SECONDS
  "build_$p"
  case $? in
    0) RESULT[$p]="${G}ok${N} in $((SECONDS - start))s → dist/$p/" ;;
    2) RESULT[$p]="${Y}parziale${N} in $((SECONDS - start))s → dist/$p/ (vedi gli avvisi sopra)"; FAILED=1 ;;
    *) RESULT[$p]="${R}fallita${N} dopo $((SECONDS - start))s"; FAILED=1 ;;
  esac
done

echo
echo "${B}Riepilogo${N}"
for p in "${TARGETS[@]}"; do printf '  %-8s %s\n' "$p" "${RESULT[$p]}"; done
exit $FAILED
