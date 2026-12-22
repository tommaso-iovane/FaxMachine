#!/usr/bin/env bash
# Backup cifrato del deploy, da lanciare sul server nella cartella del compose.
#
# Uso:
#   backup.sh                    # backup (Continuwuity si ferma per il tempo della copia)
#   backup.sh restore <cartella> # estrae l'ultimo backup in una cartella nuova
#   backup.sh check              # rilegge una parte dei dati e ne controlla l'integrità
#
# Contiene database e media di Continuwuity, file S3, certificati e configurazione, prod.env
# compreso: per questo il repository restic è cifrato. Senza la password non si recupera
# niente: tienila anche fuori dal server.
#
# `backup.env`, accanto al compose e leggibile solo da root:
#   RESTIC_REPOSITORY=sftp:utente@altro-host:/backup/fax   (o s3:…, b2:…; non lo stesso disco)
#   RESTIC_PASSWORD_FILE=/root/.restic-fax
set -euo pipefail

DIR="${BACKUP_DIR:-$PWD}"
COMPOSE_FILE="${COMPOSE_FILE:-docker-compose.prod.yml}"
ENV_FILE="${ENV_FILE:-prod.env}"
die() { printf 'xx  %s\n' "$*" >&2; exit 1; }

cd "$DIR"
[[ -f backup.env ]] || die "manca $DIR/backup.env (vedi l'intestazione di questo script)"
set -a; . ./backup.env; set +a
command -v restic >/dev/null || die "manca restic (apt install restic)"
compose() { docker compose -f "$COMPOSE_FILE" ${COMPOSE_OVERRIDE:+-f "$COMPOSE_OVERRIDE"} --env-file "$ENV_FILE" "$@"; }

case "${1:-backup}" in
  restore)
    target="${2:?cartella di destinazione}"
    [[ ! -e $target ]] || die "$target esiste già: serve una cartella nuova"
    restic restore latest --tag fax-machine --target "$target"
    exit ;;
  check) restic check --read-data-subset=5%; exit ;;
  backup) ;;
  *) die "comando sconosciuto: $1" ;;
esac

[[ -d data/continuwuity ]] || die "$DIR/data/continuwuity non c'è"
restic cat config >/dev/null 2>&1 || restic init

# Il database si copia a container fermo (copia «offline» della documentazione): a caldo i
# file di RocksDB non sarebbero coerenti tra loro. L'invio parte dopo la riaccensione.
stage="$DIR/data/.backup"
need="$(du -sk data/continuwuity | cut -f1)" free="$(df -Pk data | awk 'NR==2 {print $4}')"
((free > need + 1048576)) || die "spazio insufficiente per la copia: servono $((need / 1024)) MiB più 1 GiB"
rm -rf "$stage"; mkdir -m 700 "$stage"
restart() { compose start continuwuity >/dev/null; }
trap 'restart; rm -rf "$stage"' EXIT
compose stop -t 60 continuwuity
cp -a data/continuwuity "$stage/"
restart
trap 'rm -rf "$stage"' EXIT

files=()
for f in "$COMPOSE_FILE" "$ENV_FILE" Caddyfile.prod livekit.yaml data/s3 data/caddy; do
  [[ -e $f ]] && files+=("$f")
done
restic backup --tag fax-machine --host fax-machine "${files[@]}" data/.backup/continuwuity
restic forget --tag fax-machine --host fax-machine --prune \
  --keep-daily 7 --keep-weekly 4 --keep-monthly 6
