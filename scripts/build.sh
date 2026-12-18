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
  (cd "$APP_DIR" && dx bundle "$@" $PROFILE_FLAG --out-dir "$out" ${CI:+--verbose})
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
  local out="$DIST/linux" rc img
  bundle_each "$out" "deb appimage" --platform linux
  rc=$?
  img="$(find "$out" -maxdepth 3 -type f -name '*.AppImage' | head -1)"
  [[ -n $img ]] || return $rc
  info "AppImage: tolgo GLib, GTK e WebKitGTK incluse (si usano quelle di sistema)"
  slim_appimage "$img" && return $rc
  # Quello completo resta bianco sulle distro più nuove: meglio nessun AppImage.
  err "appimage: alleggerimento non riuscito, AppImage tolto"
  rm -f "$img"
  [[ -n "$(find "$out" -maxdepth 3 -type f -name '*.deb' | head -1)" ]] && return 2
  return 1
}

# AppImage «leggero». dx (linuxdeploy) ci mette GLib, GTK e WebKitGTK della distro di build
# (Ubuntu 22.04), ma non gli helper di WebKit: libwebkit avvia WebKitWebProcess e
# WebKitNetworkProcess dal percorso di sistema scritto al suo interno. Su una distro più
# nuova l'interfaccia (WebKit incluso) e il processo web (WebKit di sistema) hanno versioni
# diverse e la finestra resta bianca; in più la GLib inclusa non carica i moduli GIO/GTK di
# sistema (dconf, gvfs, ibus: «undefined symbol»). Si tolgono tutte le librerie tranne
# quelle che le distro di solito non hanno: l'AppImage usa la WebKitGTK di sistema come il
# .deb (serve libwebkit2gtk-4.1-0). Il runtime ELF in testa resta quello generato da dx.
APPIMAGE_KEEP_LIBS=(libxdo.so.3)

slim_appimage() {
  local img="$1" work shoff shentsize shnum off lib name k keep missing
  if ! have unsquashfs || ! have mksquashfs; then
    err "appimage: servono unsquashfs e mksquashfs (pacchetto squashfs-tools)"
    return 1
  fi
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

  # Stessa compressione (gzip) del filesystem originale: il runtime di dx la supporta.
  head -c "$off" "$img" > "$work/slim.AppImage"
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

build_mac()    { bundle_each "$DIST/mac"     "macos dmg"    --platform macos; }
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
    (cd "$APP_DIR" && dx build --platform android --target "$t" $PROFILE_FLAG) \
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

  # Come dx: assembleRelease solo se c'è una firma in [bundle.android], altrimenti l'APK
  # è firmato con la chiave di debug (installabile, ma non pubblicabile sul Play Store).
  local task=assembleDebug variant=debug
  if [[ -n $PROFILE_FLAG ]] && grep -q '^\[bundle\.android\]' "$APP_DIR/Dioxus.toml"; then
    task=assembleRelease variant=release
  fi
  info "gradle $task"
  (cd "$project" && chmod +x gradlew && ./gradlew --quiet "$task") || return 1

  local apk
  apk="$(ls "$project/app/build/outputs/apk/$variant"/*.apk 2>/dev/null | head -1)"
  [[ -n $apk ]] || { err "android: APK non trovato in $project/app/build/outputs/apk/$variant"; return 1; }
  cp "$apk" "$out/fax-machine-${version:-dev}-$variant.apk"
  info "APK: $out/fax-machine-${version:-dev}-$variant.apk"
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
    bundle_each "$DIST/windows" "nsis msi" --platform windows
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
