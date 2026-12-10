#!/usr/bin/env bash
# Rigenera le icone dell'app da `logo.png` (radice del repo). Serve ImageMagick 7 (`magick`).
#
#   crates/app/icons/generate.sh
#
# Il logo va su una piastrella chiara arrotondata: viola scuro su trasparente non si
# leggerebbe su barre e dock scuri. Due varianti:
#   - "grid": piastrella 824/1024 centrata, la griglia delle icone macOS (128 px in su);
#   - "full": piastrella quasi a filo, per le misure piccole (favicon, .ico, 32 px), dove
#     ogni pixel conta.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
src="$root/logo.png"
assets="$here/../assets"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Logo ritagliato: via gli aloni quasi trasparenti attorno ai bordi, poi trim.
magick -quiet "$src" -channel A -fx 'a<0.05?0:a' +channel -trim +repage "$tmp/logo.png"

# $1 = file di uscita, $2 = lato piastrella, $3 = raggio, $4 = larghezza del logo (su 1024)
tile() {
  local out=$1 side=$2 radius=$3 logo_w=$4
  local off=$(((1024 - side) / 2))
  magick -size 1024x1024 xc:none \
    \( -size "${side}x${side}" gradient:'#ffffff-#eadcf5' \
       \( -size "${side}x${side}" xc:none -fill white \
          -draw "roundrectangle 0,0,$((side - 1)),$((side - 1)),$radius,$radius" \) \
       -compose CopyOpacity -composite \) \
    -geometry "+$off+$off" -compose Over -composite \
    \( "$tmp/logo.png" -resize "${logo_w}x" \) -gravity center -geometry +0+8 -composite \
    "$out"
}

tile "$tmp/grid.png" 824 184 640
tile "$tmp/full.png" 984 216 800

# Pacchetti desktop (dx bundle): PNG per Linux e macOS (l'.icns lo crea il bundler), .ico per Windows.
magick -quiet "$tmp/full.png" -resize 32x32 -strip -depth 8 PNG32:"$here/32x32.png"
magick -quiet "$tmp/grid.png" -resize 128x128 -strip -depth 8 PNG32:"$here/128x128.png"
magick -quiet "$tmp/grid.png" -resize 256x256 -strip -depth 8 PNG32:"$here/128x128@2x.png"
magick -quiet "$tmp/grid.png" -resize 512x512 -strip -depth 8 PNG32:"$here/icon.png"
magick -quiet "$tmp/full.png" -define icon:auto-resize=256,64,48,32,24,16 "$here/icon.ico"

# Icona della finestra desktop: RGBA grezzo 256×256, letto con include_bytes! (niente decoder PNG).
magick -quiet "$tmp/full.png" -resize 256x256 -depth 8 "rgba:$here/window-256.rgba"

# Web: favicon e icona per la schermata Home di iOS (che vuole un'immagine opaca).
magick -quiet "$tmp/full.png" -define icon:auto-resize=48,32,16 "$assets/favicon.ico"
magick -quiet "$tmp/full.png" -resize 192x192 -strip -depth 8 PNG32:"$assets/icon-192.png"
magick -quiet "$tmp/logo.png" -resize 140x \
  -background '#f6effb' -gravity center -extent 180x180 -strip -depth 8 PNG32:"$assets/apple-touch-icon.png"

# Android: dx 0.7 scrive sempre le sue icone predefinite, quindi `scripts/build.sh android`
# copia questa cartella `res/` sopra il progetto Gradle generato prima di assemblare l'APK.
#   - ic_launcher.png: icona classica (Android < 8), la piastrella come sul desktop;
#   - ic_launcher_foreground.png + colore di sfondo: icona adattiva (Android 8+). Il primo
#     piano è 108 dp e il launcher ritaglia il centro (cerchio da 66 dp): il logo sta nel
#     55% centrale per non essere tagliato.
android="$here/android/res"
rm -rf "$android"
for d in mdpi:1 hdpi:1.5 xhdpi:2 xxhdpi:3 xxxhdpi:4; do
  name=${d%%:*} scale=${d##*:}
  dir="$android/mipmap-$name"
  mkdir -p "$dir"
  legacy=$(awk "BEGIN{print int(48*$scale)}")
  fg=$(awk "BEGIN{print int(108*$scale)}")
  logo=$(awk "BEGIN{print int(108*$scale*0.55)}")
  magick -quiet "$tmp/full.png" -resize "${legacy}x${legacy}" -strip -depth 8 PNG32:"$dir/ic_launcher.png"
  magick -quiet -size "${fg}x${fg}" xc:none \
    \( "$tmp/logo.png" -resize "${logo}x${logo}" \) -gravity center -composite \
    -strip -depth 8 PNG32:"$dir/ic_launcher_foreground.png"
done
mkdir -p "$android/mipmap-anydpi-v26" "$android/values"
cat >"$android/mipmap-anydpi-v26/ic_launcher.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />
</adaptive-icon>
EOF
cat >"$android/values/ic_launcher_background.xml" <<'EOF'
<?xml version="1.0" encoding="utf-8"?>
<resources>
    <color name="ic_launcher_background">#F3EAF9</color>
</resources>
EOF

echo "Icone rigenerate in $here e $assets"
