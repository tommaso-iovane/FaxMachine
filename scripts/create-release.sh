#!/usr/bin/env bash
# Crea una release: alza la versione, fa il push su main, aspetta la CI, firma e pubblica.
#
# Uso: scripts/create-release.sh patch|minor|major|X.Y.Z
#
# Se si interrompe dopo il push, basta finire con: scripts/sign-release.sh X.Y.Z
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
die() { printf 'xx  %s\n' "$*" >&2; exit 1; }

[[ ${1:-} =~ ^(patch|minor|major|[0-9]+\.[0-9]+\.[0-9]+)$ ]] || { sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'; exit 1; }
for c in gh minisign; do command -v "$c" >/dev/null || die "manca $c"; done
[[ -f ${MINISIGN_KEY:-$HOME/.minisign/fax-attiva.key} ]] || die "chiave di firma non trovata"
[[ $(git branch --show-current) == main ]] || die "le release partono da main"
[[ -z $(git status --porcelain -uno) ]] || die "ci sono modifiche non committate"
git fetch -q origin main
git merge-base --is-ancestor origin/main HEAD || die "main è indietro rispetto a origin: git pull"

old="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
IFS=. read -r a b c <<<"$old"
case "$1" in
  major) new="$((a + 1)).0.0" ;;
  minor) new="$a.$((b + 1)).0" ;;
  patch) new="$a.$b.$((c + 1))" ;;
  *) new="$1" ;;
esac
[[ $new != "$old" && $(printf '%s\n' "$old" "$new" | sort -V | tail -1) == "$new" ]] \
  || die "$new non è più alta di $old"

echo "Release $old → $new. Commit che vanno su GitHub (repo pubblico), più quello di versione:"
git --no-pager log --oneline origin/main..HEAD
read -rp "Procedo con commit e push su main? [s/N] " ok
[[ $ok == [sS] ]] || die "annullato"

sed -i "/^\[workspace.package\]/,/^\[/s/^version = \"$old\"/version = \"$new\"/" Cargo.toml
cargo update --workspace --offline --quiet
git commit -qm "release: v$new" Cargo.toml Cargo.lock
git push origin main

echo "Aspetto la CI. Se l'environment «release» chiede l'approvazione, dalla in Actions."
sha="$(git rev-parse HEAD)" run=""
for _ in $(seq 30); do
  run="$(gh run list --workflow release.yml --commit "$sha" --json databaseId --jq '.[0].databaseId // empty')"
  [[ -n $run ]] && break
  sleep 5
done
[[ -n $run ]] || die "il workflow Release non è partito: controlla Actions"
# Conta la bozza, non l'esito della run: macOS è facoltativo e può mancare.
gh run watch "$run" --interval 30 || die "attesa interrotta: gh run watch $run, poi scripts/sign-release.sh $new"
gh release view "v$new" >/dev/null || die "build non riuscita: gh run view $run --log-failed"

exec scripts/sign-release.sh "$new"
