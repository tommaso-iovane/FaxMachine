#!/usr/bin/env bash
# Aggiorna il deploy di produzione (deploy/docker-compose.prod.yml).
#
# Uso:
#   scripts/deploy.sh                 # build e deploy di backend, client web e Caddy
#   scripts/deploy.sh server          # solo il backend (fax-server)
#   scripts/deploy.sh web             # solo il client web
#   scripts/deploy.sh config          # solo i file di configurazione (compose, Caddy, LiveKit)
#   scripts/deploy.sh caddy           # solo il proxy (Caddy con il limite ai login)
#   scripts/deploy.sh --pull          # scarica Continuwuity, LiveKit e RustFS nelle versioni
#                                     # scritte nel compose (prima: scripts/backup.sh)
#   scripts/deploy.sh --no-build web  # carica l'immagine locale già costruita
#   scripts/deploy.sh --rollback      # torna alle immagini del deploy precedente
#
# Le immagini si costruiscono qui (il server ha 2 CPU e 4 GB) e passano con
# `docker save | ssh docker load`. prod.env resta solo sul server e non si tocca mai.
# Variabili: DEPLOY_HOST (default medium-eu), DEPLOY_DIR (default projects/fax-machine).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
HOST="${DEPLOY_HOST:-medium-eu}"
DIR="${DEPLOY_DIR:-projects/fax-machine}"
COMPOSE="sudo docker compose -f docker-compose.prod.yml --env-file prod.env"
CONFIG_FILES=(docker-compose.prod.yml Caddyfile.prod livekit.yaml)

# ---------------------------------------------------------------- output

if [[ -t 1 ]]; then
  B=$'\e[1m'; R=$'\e[31m'; G=$'\e[32m'; Y=$'\e[33m'; C=$'\e[36m'; N=$'\e[0m'
else
  B=""; R=""; G=""; Y=""; C=""; N=""
fi
info() { printf '%s==>%s %s\n' "$C$B" "$N" "$*"; }
warn() { printf '%s!!%s  %s\n' "$Y$B" "$N" "$*" >&2; }
die()  { printf '%sxx%s  %s\n' "$R$B" "$N" "$*" >&2; exit 1; }

usage() { sed -n '2,18p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }

remote() { ssh "$HOST" "cd $DIR && $*"; }

# ---------------------------------------------------------------- argomenti

BUILD=1 PULL=0 ROLLBACK=0
TARGETS=()
for a in "$@"; do
  case "$a" in
    server|web|caddy|config) TARGETS+=("$a") ;;
    all) TARGETS+=(server web caddy) ;;
    --pull) PULL=1 ;;
    --no-build) BUILD=0 ;;
    --rollback) ROLLBACK=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; die "argomento sconosciuto: $a" ;;
  esac
done
[[ ${#TARGETS[@]} -eq 0 ]] && TARGETS=(server web caddy)

want() { local t; for t in "${TARGETS[@]}"; do [[ $t == "$1" ]] && return 0; done; return 1; }

# servizio compose -> immagine e Dockerfile
service_of()    { [[ $1 == server ]] && echo fax-server || echo "$1"; }
image_of()      { echo "fax-machine/$(service_of "$1"):latest"; }
dockerfile_of() { echo "deploy/Dockerfile.$1"; }

# ---------------------------------------------------------------- controlli

info "server: $HOST:~/$DIR"
ssh -o ConnectTimeout=10 "$HOST" true || die "ssh $HOST non risponde"
remote "test -f prod.env" || die "manca ~/$DIR/prod.env sul server (vedi deploy/prod.env.example)"
# Le variabili obbligatorie si controllano prima di toccare qualcosa sul server.
missing=""
for v in $(grep -v '^ *#' "$ROOT/deploy/docker-compose.prod.yml" | grep -oE '\$\{[A-Z0-9_]+:\?' | tr -d '${:?' | sort -u); do
  remote "grep -qE '^$v=.+' prod.env" </dev/null || missing+=" $v"
done
[[ -z $missing ]] || die "in ~/$DIR/prod.env mancano:$missing (vedi deploy/prod.env.example)"
APP_HOST="$(remote "grep -m1 '^APP_HOST=' prod.env | cut -d= -f2-")"

# ---------------------------------------------------------------- rollback

if [[ $ROLLBACK == 1 ]]; then
  services=()
  for t in server web caddy; do
    want "$t" || continue
    img="$(image_of "$t")"
    remote "sudo docker image inspect ${img%:latest}:previous >/dev/null 2>&1" \
      || { warn "nessuna immagine precedente per $t"; continue; }
    info "rollback di $t"
    remote "sudo docker tag ${img%:latest}:previous $img"
    services+=("$(service_of "$t")")
  done
  [[ ${#services[@]} -gt 0 ]] && remote "$COMPOSE up -d ${services[*]}"
else

# ---------------------------------------------------------------- build

  REV="$(git -C "$ROOT" rev-parse --short HEAD)"
  if [[ -n "$(git -C "$ROOT" status --porcelain)" ]]; then
    REV="$REV-dirty"
    warn "ci sono modifiche non committate: finiscono nel deploy ($REV)"
  fi

  images=() services=()
  for t in server web caddy; do
    want "$t" || continue
    img="$(image_of "$t")"
    if [[ $BUILD == 1 ]]; then
      info "build di $img ($REV)"
      docker build -f "$ROOT/$(dockerfile_of "$t")" -t "$img" \
        --label "org.opencontainers.image.revision=$REV" "$ROOT"
    else
      docker image inspect "$img" >/dev/null 2>&1 || die "$img non esiste in locale"
    fi
    images+=("$img")
    services+=("$(service_of "$t")")
  done

# ---------------------------------------------------------------- configurazione

  # Sempre, anche senza «config»: compose e Caddyfile devono restare allineati al codice.
  # I file passano con `cat >` e non con scp/rsync, così il bind mount di Caddy vede il
  # contenuto nuovo (stesso inode).
  changed=()
  for f in "${CONFIG_FILES[@]}"; do
    local_sum="$(sha256sum "$ROOT/deploy/$f" | cut -d' ' -f1)"
    remote_sum="$(remote "sha256sum $f 2>/dev/null | cut -d' ' -f1" || true)"
    if [[ "$local_sum" != "$remote_sum" ]]; then
      info "aggiorno $f"
      ssh "$HOST" "cat > $DIR/$f" < "$ROOT/deploy/$f"
      changed+=("$f")
    fi
  done
  remote "$COMPOSE config --quiet" || die "docker-compose.prod.yml non valido con il prod.env del server"

# ---------------------------------------------------------------- invio e avvio

  if [[ ${#images[@]} -gt 0 ]]; then
    # Le immagini in uso diventano :previous, per --rollback.
    for img in "${images[@]}"; do
      remote "sudo docker image inspect $img >/dev/null 2>&1 && sudo docker tag $img ${img%:latest}:previous || true"
    done
    info "invio ${images[*]}"
    docker save "${images[@]}" | gzip -1 | ssh "$HOST" 'gunzip | sudo docker load'
  fi

  # Caddy è un'immagine nostra: al primo deploy che la usa deve esserci, anche con «config».
  remote "sudo docker image inspect fax-machine/caddy:latest >/dev/null 2>&1" \
    || die "sul server manca fax-machine/caddy:latest: lancia scripts/deploy.sh caddy"

  if [[ $PULL == 1 ]]; then
    info "aggiorno le immagini esterne"
    remote "$COMPOSE pull continuwuity livekit s3"
  fi

  info "avvio"
  # `up -d` ricrea solo i servizi con immagine o configurazione compose cambiata.
  remote "$COMPOSE up -d --remove-orphans"
  for f in "${changed[@]}"; do
    case "$f" in
      Caddyfile.prod) info "ricarico Caddy"; remote "$COMPOSE exec -T caddy caddy reload --config /etc/caddy/Caddyfile" ;;
      livekit.yaml)   info "riavvio LiveKit"; remote "$COMPOSE restart livekit" ;;
    esac
  done
  [[ ${#changed[@]} -eq 0 && ${#images[@]} -eq 0 && $PULL == 0 ]] && info "niente da aggiornare"
fi

# ---------------------------------------------------------------- verifica

info "verifica"
remote "$COMPOSE ps --format '  {{.Service}}\t{{.Status}}'"
# Percorso e codice atteso: il backend risponde 401 a /api/users senza sessione (con il
# backend spento Caddy darebbe 502); /health del backend non passa dal proxy.
# La federazione deve restare chiusa dall'esterno.
CHECKS=("/ 200" "/_matrix/federation/v1/version 404" "/_matrix/client/versions 200" "/api/users 401")
code_of() { curl -s -o /dev/null -w '%{http_code}' --max-time 10 "https://$APP_HOST$1" || true; }
ok=0
for _ in $(seq 1 15); do
  ok=1
  for c in "${CHECKS[@]}"; do
    [[ "$(code_of "${c% *}")" == "${c#* }" ]] || ok=0
  done
  [[ $ok == 1 ]] && break
  sleep 2
done
if [[ $ok == 1 ]]; then
  printf '%sok%s  https://%s risponde (app, /api, /_matrix)\n' "$G$B" "$N" "$APP_HOST"
else
  for c in "${CHECKS[@]}"; do
    printf '  %s %s (atteso %s)\n' "$(code_of "${c% *}")" "${c% *}" "${c#* }"
  done
  die "https://$APP_HOST non risponde come dovrebbe: $COMPOSE logs (in ~/$DIR)"
fi
