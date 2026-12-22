#!/usr/bin/env bash
# Installa clang dal repository apt di LLVM, controllando l'impronta della chiave che firma i
# pacchetti: niente script scaricati ed eseguiti come root. Solo per la CI (Ubuntu).
#
# Uso: scripts/install-clang.sh 21
set -euo pipefail

CLANG="${1:?versione di clang, es. 21}"
# Sylvestre Ledru - Debian LLVM packages, vedi https://apt.llvm.org
FINGERPRINT=6084F3CF814B57C1CF12EFD515CF4D18AF4F7421
KEYRING=/etc/apt/keyrings/llvm.asc

key="$(mktemp)"
trap 'rm -f "$key"' EXIT
curl -fsSL --retry 3 -o "$key" https://apt.llvm.org/llvm-snapshot.gpg.key
# Il file deve contenere quella chiave e nessun'altra.
got="$(gpg --batch --show-keys --with-colons "$key" | awk -F: '/^pub/ {p=1} /^fpr/ && p {print $10; p=0}')"
[[ $got == "$FINGERPRINT" ]] || { echo "chiave di apt.llvm.org inattesa: $got" >&2; exit 1; }

sudo install -D -m 644 "$key" "$KEYRING"
. /etc/os-release
echo "deb [signed-by=$KEYRING] https://apt.llvm.org/$VERSION_CODENAME/ llvm-toolchain-$VERSION_CODENAME-$CLANG main" \
  | sudo tee /etc/apt/sources.list.d/llvm.list >/dev/null
sudo apt-get update
sudo apt-get install -y --no-install-recommends "clang-$CLANG"
