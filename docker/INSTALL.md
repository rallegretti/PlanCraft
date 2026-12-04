# Run PlanCraft Server with Docker

Two containers, pulled from GitHub's container registry:

| Image | Port | What it does |
|---|---|---|
| `ghcr.io/rallegretti/plancraft-server` | 47340 | PlanCraft Server: shares plans for live co-editing from the PlanCraft desktop app |
| `ghcr.io/rallegretti/plancraft-status` | 8443 (HTTPS) | Status page: server health, plans, adding plans, user accounts, shared file library |

You need Docker on a Linux machine (Intel/AMD). Everything below runs on that machine.

## Quick start: Docker Compose (recommended)

```
mkdir plancraft && cd plancraft
curl -O https://raw.githubusercontent.com/rallegretti/PlanCraft/main/docker/compose.yaml
docker compose up -d
```

That's it. Then:

1. Open **https://THIS-MACHINE:8443** (use the machine's name or IP). Your browser warns about the certificate the first time; accept it (see [HTTPS](#https) to remove the warning).
2. Sign in as **admin**, password **plancraft**. You're asked to choose a new password straight away. Do it: until you do, anyone on your network can sign in as admin, in PlanCraft as well.
3. In the PlanCraft desktop app: **File > Open from Server**, enter `THIS-MACHINE:47340`, sign in as admin with your new password. Check the key fingerprint matches the one on the status page.

## Quick start: docker run

The same thing without Compose. Two containers share a network so the status page can see the server:

```
docker network create plancraft

docker run -d --name plancraft --network plancraft --restart unless-stopped --init \
  -p 47340:47340 \
  -v plancraft-plans:/plans -v plancraft-config:/config \
  ghcr.io/rallegretti/plancraft-server:latest

docker run -d --name plancraft-status --network plancraft --restart unless-stopped \
  -p 8443:8443 \
  -v plancraft-plans:/plans -v plancraft-config:/config \
  -v plancraft-library:/library -v plancraft-certs:/certs \
  ghcr.io/rallegretti/plancraft-status:latest
```

Then follow steps 1 to 3 above. Only want the server, no status page? Run just the first two commands; manage users with the commands under [Users](#users).

Compose and `docker run` use the same volume names, so you can switch between them without losing anything.

## Quick start: Portainer

**Stacks > Add stack > Web editor**, paste the contents of [`compose.yaml`](compose.yaml), **Deploy the stack**. Then steps 1 to 3 above. To update later: open the stack, **Update the stack** with **Re-pull image** on.

## Settings

All optional. With Compose, put them in a file named `.env` next to `compose.yaml`, then `docker compose up -d` again. With `docker run`, pass the `PLANCRAFT_*` ones as `-e NAME=value` and change the `-p` ports.

| Setting (.env) | `docker run` | Default | What it does |
|---|---|---|---|
| `PLANCRAFT_VERSION` | image tag | `latest` | Pin a release, for example `v0.11.1`. Keep it the same as the desktop app everyone uses. |
| `ADMIN_USER` | `PLANCRAFT_ADMIN_USER` | `admin` | First admin's name. **Very first start only.** |
| `ADMIN_PASSWORD` | `PLANCRAFT_ADMIN_PASSWORD` | `plancraft` | First admin's password. **Very first start only**; changing it later does nothing. |
| `SERVER_PORT` | `-p ____:47340` | `47340` | Port for PlanCraft on this machine. |
| `STATUS_PORT` | `-p ____:8443` | `8443` | Port for the status page on this machine. Not 9443 if you run Portainer. |
| `STATUS_HOSTNAMES` | `STATUS_HOSTNAMES` | `localhost` | Names and IPs people type to reach the status page, comma-separated, for its self-signed certificate. |
| `MAX_UPLOAD_MB` | `MAX_UPLOAD_MB` | `50` | Largest file people can put in the library. |

## Users

Three roles, the same as PlanCraft's:

| | In PlanCraft | On the status page |
|---|---|---|
| viewer | opens plans read-only | looks, downloads, changes own password |
| editor | also changes plans | also adds new plans to the server |
| admin | everything | also adds, changes and removes users, manages the library, sees activity logs |

**On the status page (admins):** Users > **Add a user**, or **Manage** on a row to change a role, set access to one plan (`none` hides it from them), reset a password or remove someone. Every account change asks for your own password again. You can't remove or demote yourself, so there's always an admin. Give people their password; they change it under **My password**.

**From the command line** (no status page, or every admin locked out):

```
docker exec -it plancraft plancraft-server user add ana --role editor --config /config
docker exec -it plancraft plancraft-server user passwd ana --config /config
docker exec -it plancraft plancraft-server user role ana none --plan "Budget.plancraft" --config /config
docker exec -it plancraft plancraft-server user remove ana --config /config
docker exec plancraft plancraft-server user list --config /config
```

Compose and `docker run` both name the containers `plancraft` and `plancraft-status`, so these work either way. Changes apply straight away; no restart.

## Putting plans on the server

The PlanCraft app opens plans from a server but doesn't upload them. The server shares every `.plancraft` file in its plans volume and rereads it each time someone opens **File > Open from Server**.

- **Status page:** Plans > **Add plan to server** (editors and admins). New names only: a plan already on the server is never replaced, because people may have it open.
- **Command line:** this writes the file as the server's own user, so it can save to it:
  ```
  docker exec -i plancraft sh -c 'cat > "/plans/My Plan.plancraft"' < "My Plan.plancraft"
  ```

After adding a plan, close your own copy and work from the server's. There's no Save for server plans: every change is written to a journal on disk the moment it's made and into the plan file within a minute, and everyone with the plan open sees it live.

## HTTPS

The status page only speaks HTTPS. On first start it makes a self-signed certificate for `STATUS_HOSTNAMES`, so browsers warn until you accept it. For no warning, put a real certificate in the certs volume as `cert.pem` (full chain) and `key.pem`, then restart the status container:

```
docker exec -i plancraft-status sh -c 'cat > /certs/cert.pem' < cert.pem
docker exec -i plancraft-status sh -c 'umask 077; cat > /certs/key.pem' < key.pem
docker restart plancraft-status
```

- **Tailscale:** `tailscale cert MACHINE.TAILNET.ts.net` gives a trusted certificate for that name (renew every 90 days).
- **Your own domain:** Let's Encrypt with a DNS challenge (certbot or acme.sh with your DNS provider's plugin).

Port 47340 is PlanCraft's own encrypted protocol, not web traffic: it can't go behind an HTTP reverse proxy (Nginx, Caddy, Traefik). The status page can.

## Updating

PlanCraft Server and the desktop app should be the same version.

```
docker compose pull && docker compose up -d
```

With `docker run`: `docker pull` both images, then `docker rm -f plancraft plancraft-status` and run the two `docker run` commands again. Your data is in the volumes and stays.

## Backups

Everything lives in four volumes. `plancraft-config` holds the server's key and users: lose the key and every PlanCraft app warns that the server looks different. Never share it.

```
docker run --rm -v plancraft-plans:/plans -v plancraft-config:/config -v plancraft-library:/library \
  -v "$PWD":/backup debian:bookworm-slim tar czf /backup/plancraft-backup.tgz /plans /config /library
```

## Using folders instead of volumes

To keep the data in folders you choose, replace each volume with a folder path (for example `-v /srv/plancraft/plans:/plans`). The containers run as user 1000, so the folders must belong to it: `sudo chown -R 1000:1000 /srv/plancraft`. On Fedora, RHEL and other SELinux systems, add `:z` (lowercase) to each folder mount (`/srv/plancraft/plans:/plans:z`). Lowercase matters: the plans and config folders are shared by both containers, and uppercase `:Z` would label each folder for one container only, locking the other out.

## Security notes

- Keep 47340 and 8443 off the internet: don't forward them on your router. For access from outside, use a VPN such as Tailscale.
- Change the default password at first sign-in (the status page insists).
- Account changes made on the status page are logged in the config volume (`status-audit.log`); admins see them under Activity.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `port is already allocated` | Something else uses the port (Portainer uses 9443). Change `STATUS_PORT` or `SERVER_PORT`. |
| Status page "can't be reached" | Use `https://`, not `http://`. |
| Server log: `nobody can sign in yet` | The config volume has no users and the first-start admin wasn't created. Add one with `docker exec -it plancraft plancraft-server user add admin --role admin --config /config`. |
| `Permission denied` in a log | Folders instead of volumes: `chown -R 1000:1000` them, and add `:z` (lowercase) on SELinux systems. |
| Portainer re-pull fails | You built the images yourself (`plancraft-server:local`); re-pull only works for the ghcr.io images. |

Logs: `docker logs plancraft` and `docker logs plancraft-status` (or `docker compose logs`).
