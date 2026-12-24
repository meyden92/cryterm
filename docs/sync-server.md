# Run the sync server

This guide leads from an empty machine to a running sync server, and then through backups and updates. All commands run on the machine of the sync server, in the folder with its `compose.yaml`, unless a step says otherwise.

The app can turn the sync on for a first device only, and its lock screen cannot sign in yet. Until it can, use the sync server for trying it out.

## What you need

- A machine with Docker 25 or newer and its Compose plugin, x64 or arm64.
- A domain for the sync server, such as `sync.example.org`, and a reverse proxy that serves it over HTTPS. The sync server itself speaks only HTTP.
- A sign-in service that speaks OpenID Connect, such as [Pocket ID](https://pocket-id.org) 3.3 or newer.

Run exactly one instance of the sync server. It reports changes to the devices from its memory, so devices connected to different instances would not hear of each other.

## 1. Create the client in the sign-in service

In Pocket ID, create an OIDC client with these settings:

| Setting | Value |
| :-- | :-- |
| Type | Confidential |
| Callback URL | `https://sync.example.org/sign-in/callback`, with your own domain |
| Allowed groups | Those who may use the sync server. Without a group, nobody can sign in, unless you allow all users. |
| Allow device code sign-in | Off. The sync server does not use it. |
| Skip consent screen | As you like. If it is off, Pocket ID asks once for every new device. |

Note the client ID and the client secret. Pocket ID shows the secret only once.

Another sign-in service works as well if it

- signs users in anew when asked with `prompt=login` and `max_age=0`, and names the time in the claim `auth_time`,
- gives this client refresh tokens with the scope `offline_access`,
- signs ID tokens with a public key, such as RS256 or ES256, and not with the client secret.

Once an hour the sync server uses the refresh token to ask whether the user may still sign in. If you block somebody in the sign-in service, their devices lose access to the sync server within the hour, as long as it can reach the sign-in service. They keep their local copy of the vault.

## 2. Start the sync server

Create a folder with this `compose.yaml`:

```yaml
name: cryterm-sync

services:
  sync-server:
    image: ghcr.io/meyden92/cryterm-sync-server:${CRYTERM_VERSION:?}
    restart: unless-stopped
    ports:
      - "127.0.0.1:8080:8080"
    environment:
      DATABASE_URL: postgres://cryterm:${POSTGRES_PASSWORD:?}@postgres:5432/cryterm
      CRYTERM_PUBLIC_URL: ${CRYTERM_PUBLIC_URL:?}
      CRYTERM_OIDC_ISSUER: ${CRYTERM_OIDC_ISSUER:?}
      CRYTERM_OIDC_CLIENT_ID: ${CRYTERM_OIDC_CLIENT_ID:?}
      CRYTERM_OIDC_CLIENT_SECRET: ${CRYTERM_OIDC_CLIENT_SECRET:?}
    healthcheck:
      # The image has no curl.
      test:
        - CMD
        - bash
        - -c
        - >-
          exec 3<>/dev/tcp/127.0.0.1/8080 &&
          printf 'GET /health HTTP/1.0\r\n\r\n' >&3 &&
          grep -q '200 OK' <&3
      interval: 30s
      timeout: 5s
      start_period: 30s
      start_interval: 1s

  postgres:
    image: postgres:18
    restart: unless-stopped
    environment:
      POSTGRES_USER: cryterm
      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD:?}
      POSTGRES_DB: cryterm
    volumes:
      - postgres:/var/lib/postgresql

volumes:
  postgres:
```

Beside it, create a file `.env` that only you can read (`chmod 600 .env`), with your own values:

```sh
CRYTERM_VERSION=0.1
CRYTERM_PUBLIC_URL=https://sync.example.org
CRYTERM_OIDC_ISSUER=https://id.example.org
CRYTERM_OIDC_CLIENT_ID=the-client-id
CRYTERM_OIDC_CLIENT_SECRET=the-client-secret
# Made with: openssl rand -hex 32
POSTGRES_PASSWORD=
```

`CRYTERM_VERSION` is a [release](https://github.com/meyden92/cryterm/releases) without its last number. The tag `X.Y` gets only corrections, while `latest` could turn a restart into an update to a new version. `X.Y.Z` stays on one release. A pre-release has only its full version, such as `1.2.0-rc.1`.

Until the first release there is no published image. Build it in another folder, and set `CRYTERM_VERSION=0.1`. To update, fetch the newest code and build again instead of pulling the image:

```sh
git clone https://github.com/meyden92/cryterm.git
cd cryterm
docker build --file crates/cryterm-sync-server/Dockerfile \
    --tag ghcr.io/meyden92/cryterm-sync-server:0.1 .
```

Then start both, back in the folder with `compose.yaml`:

```sh
docker compose up --detach --wait
```

### All variables of the sync server

| Variable | Default | Meaning |
| :-- | :-- | :-- |
| `DATABASE_URL` | Required | The Postgres database, as `postgres://user:password@host:port/database`. Characters with a meaning in URLs have to be percent-encoded in the password, so the guide uses one of digits and letters. The connection is not encrypted: keep it on a private network, as Compose does. |
| `CRYTERM_PUBLIC_URL` | Required | The address where devices and browsers reach the sync server, such as `https://sync.example.org`. |
| `CRYTERM_OIDC_ISSUER` | Required | The address of the sign-in service, such as `https://id.example.org`. |
| `CRYTERM_OIDC_CLIENT_ID` | Required | The ID of the client from step 1. |
| `CRYTERM_OIDC_CLIENT_SECRET` | Required | The secret of that client. |
| `CRYTERM_LISTEN_ADDR` | `0.0.0.0:8080` in the image, otherwise `127.0.0.1:8080` | IP address and port to listen on. |
| `RUST_LOG` | `info` | How much is logged, such as `debug`. |

Both addresses need `https://`, except for `localhost` and `127.0.0.1`. To set one of the last two variables, add it under `environment` in `compose.yaml`: the file passes on only what it names.

The process in the image does not run as root.

## 3. Set up the reverse proxy

The reverse proxy has to

- serve the domain over HTTPS and pass everything on to `127.0.0.1:8080`,
- take requests of up to 24 MiB: an encrypted vault has at most 16 MiB, and grows by a third on its way,
- give an upload 2 minutes,
- pass on `/events` unbuffered, and keep its connections open for as long as something arrives. The sync server sends a sign of life every 15 seconds.

A connection to `/events` that is cut anyway costs nothing: the device connects again and fetches what it has missed.

### Caddy

Caddy does all of this on its own:

```caddyfile
sync.example.org {
    reverse_proxy 127.0.0.1:8080
}
```

If Caddy itself runs in Docker, `127.0.0.1` is its own container. Put both into one network then, and use `sync-server:8080`. Keep the network `default` as well, as in the example for Traefik.

### Traefik

Traefik gives a request 60 seconds, which is not enough for a large vault on a slow line. Raise that in its static configuration, for the entry point with HTTPS:

```yaml
entryPoints:
  websecure:
    address: ":443"
    transport:
      respondingTimeouts:
        readTimeout: 120s
```

The limit may also cut `/events` after 2 minutes, which costs nothing, as said above.

If Traefik runs in Docker, put the sync server into its network as well, and replace `ports` with labels. Use the names of your own network, entry point and certificate resolver. Without `default`, the sync server would no longer reach Postgres:

```yaml
    networks:
      - default
      - traefik
    labels:
      traefik.enable: "true"
      traefik.docker.network: traefik
      traefik.http.routers.cryterm-sync.rule: Host(`sync.example.org`)
      traefik.http.routers.cryterm-sync.entrypoints: websecure
      traefik.http.routers.cryterm-sync.tls.certresolver: letsencrypt
      traefik.http.services.cryterm-sync.loadbalancer.server.port: "8080"
```

At the end of the file, name that network:

```yaml
networks:
  traefik:
    external: true
```

### Coolify

Create a resource of the type Docker Compose with the file from step 2, without `name` and `ports`. Coolify asks for the variables. Give the service `sync-server` the domain `https://sync.example.org:8080`: the port tells Coolify where the service listens, and is not part of the public address. The proxy of Coolify is Traefik, so its time limit applies here as well.

There is no folder with `compose.yaml` for the commands below. To update, change `CRYTERM_VERSION` in Coolify and deploy again. To back up and restore, use the machine of Coolify, where `docker ps` shows the names of the containers: run `docker exec --interactive <Postgres container>` instead of `docker compose exec -T postgres`. To restore, first stop only the sync server with `docker stop <sync server container>`, and start it afterwards with `docker start`. Postgres has to keep running. To go back to an older version, deploy that version after restoring instead of using `docker start`.

### Limit sign-ins from the internet

Anyone who reaches the sync server can begin a sign-in, and it keeps at most 1000 unfinished ones, for 10 minutes each. If it is reachable from the internet, let the reverse proxy limit how often one address may request `/sign-in`, so that nobody can keep others from signing in. Caddy needs a plugin for that. If there is another proxy in front of yours, make sure that it does not count all users as one address. In Traefik, add these labels:

```yaml
      traefik.http.routers.cryterm-sync-sign-in.rule: Host(`sync.example.org`) && Path(`/sign-in`)
      traefik.http.routers.cryterm-sync-sign-in.entrypoints: websecure
      traefik.http.routers.cryterm-sync-sign-in.tls.certresolver: letsencrypt
      traefik.http.routers.cryterm-sync-sign-in.middlewares: cryterm-sync-sign-in
      traefik.http.middlewares.cryterm-sync-sign-in.ratelimit.average: "10"
      traefik.http.middlewares.cryterm-sync-sign-in.ratelimit.period: 1m
      traefik.http.middlewares.cryterm-sync-sign-in.ratelimit.burst: "10"
```

## 4. Check that it works

```sh
curl https://sync.example.org/health
curl https://sync.example.org/info
```

`/health` answers with `{"status":"ok"}`, and with `503` and `{"status":"database_unavailable"}` as long as Postgres does not answer within 2 seconds. `/info` names `cryterm-sync-server` and its version.

The sync server also starts without Postgres and recovers on its own once Postgres is back. Until its tables exist, everything but `/health` and `/info` answers with `503`. The log says `the tables are ready` once it can be used.

Then connect the first device: it only needs the address `sync.example.org`. The first device creates the vault. Every further one has to be approved on a device that already has it.

## Back up

This saves the database of the sync server. It is not the backup that users make in the app.

```sh
umask 077
docker compose exec -T postgres \
    pg_dump --username=cryterm --format=custom cryterm > "cryterm-sync-$(date +%F-%H%M).dump"
```

The sync server can keep running. The backup contains the vaults only encrypted: without a device or a recovery code nobody can read them. It also contains who has which devices, refresh tokens of the sign-in service and the unlock secrets of the devices. Keep it as safe as the server, and on another machine. To run the commands on a schedule, such as with cron, put them into a script that first changes to this folder. In a crontab itself, `%` has a special meaning.

Keep a copy of `.env` in a safe place as well. A new machine needs it, and Pocket ID does not show the client secret again.

## Restore a backup

This replaces the whole database. It also works with an empty Postgres, such as on a new machine after step 2. Never let a restored copy run beside the original: each would use up the refresh tokens of the other, and the users would have to sign in again.

```sh
docker compose stop sync-server
docker compose exec -T postgres \
    pg_restore --username=cryterm --dbname=postgres --clean --if-exists --create \
    --exit-on-error < cryterm-sync-2026-12-24-0300.dump
docker compose up --detach --wait
```

An old backup costs no changes, as long as one device still has them:

- Devices with newer changes upload them again.
- Devices that were removed or reported lost after the backup have their access back, until another device of the same user connects and removes them again. So open CryTerm on one of the other devices right after restoring. If a device was reported lost, that also replaces the old state with the one under the new key.
- Most users have to sign in once more, because the refresh tokens in the backup are used up by then.
- Devices that joined after the backup are unknown to the sync server. They sign in again and need a new approval, but keep their vault and their changes. If the vault is locked there, signing in cannot open it: use Quick Unlock or the recovery code.

Without any backup, the last point applies to every device once the database is lost.

## Update

1. [Back up](#back-up).
2. Set `CRYTERM_VERSION` in `.env` to the new version.
3. Fetch the image and restart:

   ```sh
   docker compose pull
   docker compose up --detach --wait
   ```

The same commands get the corrections for the versions you have, also for Postgres. The sync server changes its tables itself when it starts, and then logs `the tables are ready`.

An older version cannot use the changed tables. To go back, set the old version in `.env` and [restore the backup](#restore-a-backup) from before the update. `/info` then names the old version.

If a new version speaks another protocol, the app says which side needs an update, the app or the sync server. Until then the devices keep working with their local copies.

## Troubleshooting

`docker compose logs sync-server` shows the reasons.

### It does not start

| Message | Cause |
| :-- | :-- |
| `… is not set, expected …` | A variable is missing. |
| `… is invalid, expected …` | The variable has another format. The log does not show the value, because it can be a secret. |
| `failed to listen on …` | With a `CRYTERM_LISTEN_ADDR` of your own: another program uses the address, or it does not belong to this machine. |

If port 8080 of the machine is taken, Docker itself reports that. Change the first `8080` under `ports`, and the port in the reverse proxy.

### `/health` answers with 503

| Message | Cause |
| :-- | :-- |
| `Postgres answered with error code 28P01` | The password is wrong. Postgres sets it only when it creates its volume, so changing it in `.env` later is not enough. |
| `Postgres answered with error code 3D000` | The database does not exist. |
| `Postgres answered with error code …` | See the [error codes of Postgres](https://www.postgresql.org/docs/18/errcodes-appendix.html). |
| `no answer from Postgres within 2s` | Postgres hangs, or something drops the connection. |
| `error communicating with database: …` | Postgres is not running or not reachable. |
| `cannot prepare the tables yet: …` | One of the reasons above, when the sync server starts. It tries again every second. |
| `DATABASE_URL has a user name or password with characters that cannot be used` | Use a password of digits and letters. |

### `/health` answers with 200, but everything else with 503

| Message | Cause |
| :-- | :-- |
| `cannot prepare the tables yet: migration … was previously applied but is missing …` | This version is older than the tables. Set the newer one again, or restore a backup from before the update. |
| `cannot prepare the tables yet: not finished within …` | Postgres stopped answering while the tables were changed. It tries again. |

### Signing in fails

| Message | Cause |
| :-- | :-- |
| `the sign-in service cannot be used: …` | It cannot be reached from the container, or its certificate is not valid. The reason follows. |
| `… it names another issuer than CRYTERM_OIDC_ISSUER` | The address has to be the one the sign-in service gives as `issuer` in `/.well-known/openid-configuration`. |
| `… one of its endpoints has no https://` | The sign-in service does not know that it is reached over HTTPS. In Pocket ID, `APP_URL` has to begin with `https://`. |
| `the sign-in service gave out no refresh token …` | The client does not have the scope `offline_access`. |
| `the sign-in service cannot be used: it answered with 4…` with `invalid_client` | The client ID or the client secret is wrong. |
| `the code was refused` | The code of the sign-in service was used before or has expired, or the callback URL differs. |
| `the clocks of this machine, of Postgres and of the sign-in service differ …` | Set the clocks with NTP. |
| `the ID token has no auth_time`, `the user has not signed in anew` | The sign-in service ignores `max_age` or `prompt=login` and cannot be used. |
| `the ID token is not signed with a public key`, `… with an unsupported key` | Set the client to RS256 or ES256. |
| `… is signed with an unknown key`, `the ID token is invalid: …`, `a claim of the ID token is missing or malformed`, `there is no ID token` | The sign-in service does not follow OpenID Connect, or something between it and the sync server changes its answers. |
| `a sign-in was turned down or cancelled at the sign-in service` | The user cancelled, or is in none of the allowed groups. |
| `turned down a sign-in, because 1000 others are open` | See [Limit sign-ins from the internet](#limit-sign-ins-from-the-internet). |

If the browser says `This sign-in has expired. Start again in CryTerm.`, it took more than 10 minutes. Nothing is in the log then.

If the sign-in service shows an error about the callback URL and nothing is in the log, the URL in the client is not exactly `CRYTERM_PUBLIC_URL` followed by `/sign-in/callback`.
