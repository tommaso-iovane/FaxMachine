#!/usr/bin/env bash
# Firma e pubblica una release preparata in bozza dalla CI.
#
# Uso:
#   scripts/sign-release.sh 0.4.6              # scarica, firma, carica e pubblica v0.4.6
#   scripts/sign-release.sh --no-publish 0.4.6 # come sopra, ma lascia la bozza
#
# Da lanciare su un computer fidato, con `gh` autenticato e `minisign`. Crea `release.json`
# (nome, dimensione e SHA-256 di ogni pacchetto, più la versione) e lo firma: le app
# installano solo i pacchetti elencati lì.
#
# Chiavi, una volta sola:
#   minisign -G -p fax-attiva.pub  -s fax-attiva.key    # attiva
#   minisign -G -p fax-riserva.pub -s fax-riserva.key   # di riserva
# La seconda riga di ogni .pub (RW…) va in crates/app/release-keys.txt. I .key non vanno mai
# nel repository né su GitHub: conservali in due posti diversi, con una password.
#
# Variabili: MINISIGN_KEY (default ~/.minisign/fax-attiva.key).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KEY="${MINISIGN_KEY:-$HOME/.minisign/fax-attiva.key}"
KEYS="$ROOT/crates/app/release-keys.txt"
die() { printf 'xx  %s\n' "$*" >&2; exit 1; }

PUBLISH=1 VERSION=""
for a in "$@"; do
  case "$a" in
    -h|--help) sed -n '2,20p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    --no-publish) PUBLISH=0 ;;
    *) VERSION="${a#v}" ;;
  esac
done
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "serve la versione, es. scripts/sign-release.sh 0.4.6"
for c in gh minisign python3; do command -v "$c" >/dev/null || die "manca $c"; done
[[ -f $KEY ]] || die "chiave non trovata: $KEY (MINISIGN_KEY)"
KEY="$(realpath "$KEY")"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$ROOT"
gh release download "v$VERSION" --dir "$work/pkg"
rm -f "$work/pkg/release.json" "$work/pkg/release.json.minisig"

python3 - "$VERSION" "$work/pkg" > "$work/release.json" <<'PY'
import hashlib, json, pathlib, sys
files = []
for p in sorted(pathlib.Path(sys.argv[2]).iterdir()):
    with p.open("rb") as f:
        files.append({"name": p.name, "size": p.stat().st_size,
                      "sha256": hashlib.file_digest(f, "sha256").hexdigest()})
if not files:
    sys.exit("nessun pacchetto nella release")
print(json.dumps({"version": sys.argv[1], "files": files}, indent=2))
PY
cat "$work/release.json"
echo
read -rp "Firmare e caricare questi pacchetti per v$VERSION? [s/N] " ok
[[ $ok == s || $ok == S ]] || die "annullato"

minisign -S -s "$KEY" -m "$work/release.json" -t "fax-machine v$VERSION"
# La firma deve valere per una delle chiavi che l'app contiene.
valid=0
while read -r k; do
  minisign -V -q -P "$k" -m "$work/release.json" 2>/dev/null && valid=1
done < <(grep -E '^RW' "$KEYS" || true)
[[ $valid == 1 ]] || die "la chiave usata non è tra quelle di crates/app/release-keys.txt"

gh release upload "v$VERSION" "$work/release.json" "$work/release.json.minisig" --clobber
if [[ $PUBLISH == 1 ]]; then
  gh release edit "v$VERSION" --draft=false --latest
  echo "v$VERSION pubblicata"
else
  echo "v$VERSION firmata, ancora in bozza"
fi
