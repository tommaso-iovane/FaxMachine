# Operazioni sul deploy

Comandi per `docker-compose.prod.yml`, da lanciare sul server nella cartella del compose.

## Host separato per i file

I file delle stanze stanno su un'origine diversa da quella dell'app: di norma `RTC_HOST`, che
ha già DNS e certificato. Per un host dedicato (facoltativo): record DNS verso il server e
`S3_HOST=…` in `prod.env`. `scripts/deploy.sh` si ferma prima di cambiare qualcosa se manca una
variabile obbligatoria.

## Backup (facoltativo)

`scripts/backup.sh` (copialo accanto al compose) salva in un repository
[restic](https://restic.net) cifrato database e media di Continuwuity, file, certificati e
configurazione. Continuwuity si ferma solo per il tempo della copia locale.

```bash
sudo apt install restic
sudo sh -c 'umask 077; openssl rand -base64 32 > /root/.restic-fax'   # tienila anche altrove
sudo sh -c 'umask 077; cat > backup.env' <<'EOF'
RESTIC_REPOSITORY=sftp:utente@altro-host:/backup/fax
RESTIC_PASSWORD_FILE=/root/.restic-fax
EOF
sudo ./backup.sh
```

Ogni notte, con systemd (`/etc/systemd/system/fax-backup.service` e `.timer`):

```ini
[Service]
Type=oneshot
WorkingDirectory=/percorso/del/compose
ExecStart=/percorso/del/compose/backup.sh
```

```ini
[Timer]
OnCalendar=*-*-* 04:30
Persistent=true
[Install]
WantedBy=timers.target
```

### Ripristino

Da provare ogni tanto, su un'altra macchina: un backup mai ripristinato non è un backup.

```bash
sudo ./backup.sh restore /percorso/nuovo
cd /percorso/nuovo
sudo mv data/.backup/continuwuity data/continuwuity && sudo rmdir data/.backup
sudo docker compose -f docker-compose.prod.yml --env-file prod.env up -d
```

`data/s3` deve restare dell'utente 10001 (restic conserva i proprietari se gira come root).
La versione di Continuwuity deve essere quella del backup o una più recente.

## Chiave S3 limitata al bucket

Il backend funziona con la chiave root di RustFS, ma gli basta il suo bucket. `rc` è il
client di RustFS; `s3-policy.json` è in questa cartella.

```bash
sudo docker run --rm -it --network fax-machine_default \
  -v "$PWD/s3-policy.json:/p.json:ro" --entrypoint sh rustfs/rc:v0.1.40
export HOME=/tmp
rc alias set r http://s3:9000 <S3_ACCESS_KEY>      # chiede la chiave segreta
rc admin policy create r fax-app /p.json
rc admin user add r fax-app                        # chiede la nuova chiave segreta
rc admin policy attach r fax-app --user fax-app
```

Poi `S3_APP_ACCESS_KEY=fax-app` e `S3_APP_SECRET_KEY=…` in `prod.env`, e
`docker compose … up -d fax-server`. Cambiare chiave invalida i link già firmati, che durano
comunque poco.

## Aggiornare i servizi esterni

Le versioni sono fissate nel compose con tag e digest. Una alla volta: leggi le note di
rilascio, fai un backup, cambia tag e digest (`docker buildx imagetools inspect <immagine>`),
poi `scripts/deploy.sh config --pull`. Mai tornare a una versione precedente di Continuwuity
sullo stesso database: si ripristina il backup.

## Pubblicare una release

Da `main`, su un computer fidato con la chiave di firma:

```bash
scripts/create-release.sh patch     # oppure minor, major, o una versione X.Y.Z
```

Alza la versione, fa il push, aspetta che la CI prepari la release in bozza e poi lancia
`scripts/sign-release.sh <versione>`, che firma l'elenco dei pacchetti e pubblica. Se si
interrompe dopo il push, basta lanciare quest'ultimo. Le chiavi si creano una volta
(`scripts/sign-release.sh --help`). Le app che hanno questo controllo rifiutano le release
senza firma; quelle più vecchie si aggiornano ancora come prima, quindi la protezione vale
dalla release successiva alla prima che lo contiene.
