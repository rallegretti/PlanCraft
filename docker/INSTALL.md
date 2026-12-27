# Run PlanCraft Server with Docker

One container, pulled from GitHub's container registry: `ghcr.io/rallegretti/plancraft-server`, which shares plans on port 47340 for live co-editing from the PlanCraft desktop app.

You need Docker on a Linux machine (Intel/AMD). Everything below runs on that machine.

## Quick start: Docker Compose (recommended)

Use your desktop app's version in place of `v0.11.1` below. There is no `latest`: you always choose the version.

```
mkdir plancraft && cd plancraft
curl -O https://raw.githubusercontent.com/rallegretti/PlanCraft/v0.11.1/docker/compose.yaml
```

Create a file named `.env` beside `compose.yaml` with the version and a password for the first admin (at least 8 characters; there is no default password):

```
PLANCRAFT_VERSION=v0.11.1
ADMIN_PASSWORD=choose-a-long-password
```

Then start it:

```
docker compose up -d
```

**Download `compose.yaml` from the release (the `v0.11.1` in the address), not from `main`.** The desktop app and the server must speak the same protocol version, and `main` can be ahead of the release you have installed. The file from your release names an image of the same release.

Then, in the PlanCraft desktop app: **File > Open from Server**, enter `THIS-MACHINE:47340`, sign in as admin with the password you set. Check the key fingerprint matches the one in `docker logs plancraft`.

## Quick start: docker run

The same thing without Compose:

```
docker run -d --name plancraft --hostname plancraft --restart unless-stopped --init \
  --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges:true \
  --log-opt max-size=10m --log-opt max-file=3 \
  -p 47340:47340 \
  -v plancraft-plans:/plans -v plancraft-config:/config \
  -v "$PWD/admin-password.txt":/run/secrets/admin-password:ro \
  -e PLANCRAFT_ADMIN_PASSWORD_FILE=/run/secrets/admin-password \
  ghcr.io/rallegretti/plancraft-server:v0.11.1
```

`admin-password.txt` is a file holding the first admin's password (8 or more characters) on one line. Prefer a file to `-e PLANCRAFT_ADMIN_PASSWORD=...`: an environment variable shows up in `docker inspect`. The server never sees either one; the container's startup script reads it, creates the admin and unsets it.

To create the first admin yourself instead, with no password in a file or variable, leave those out and run once before starting:

```
docker run --rm -it -v plancraft-config:/config ghcr.io/rallegretti/plancraft-server:v0.11.1 user add NAME --role admin --config /config
```

The `--read-only` to `--log-opt` lines are hardening, and `compose.yaml` has the same: the server's root file system is read-only (it writes only to the two volumes and a temporary `/tmp`), it has no Linux capabilities and can't gain any, and its log is capped at three files of 10 MB. `--hostname plancraft` gives the container a fixed name instead of a random id that changes every time it is recreated; the server shows its host name in PlanCraft and writes it in its plan lock files. Compose sets the same name.

Compose and `docker run` use the same volume names, so you can switch between them without losing anything.

## Quick start: Portainer

**Stacks > Add stack > Web editor**, paste the contents of [`compose.yaml`](compose.yaml), **Deploy the stack**. In the **Environment variables** section add `PLANCRAFT_VERSION` (for example `v0.11.1`) and `ADMIN_PASSWORD`. Paste the `compose.yaml` of your release (see above), not the one on `main`. Then connect as above. To update later: change `PLANCRAFT_VERSION` and paste the new release's `compose.yaml`, then **Update the stack**.

## Letting PlanCraft find the server by name (Linux only)

By default people type the server's address in **File > Open from Server**. Docker's usual network hides the server from the local network, so it can't announce itself and the container starts with `--no-announce`.

If you want the server to show up in that window on its own, use [`compose.host.yaml`](compose.host.yaml) **instead of** `compose.yaml`. It puts the container on the machine's own network (`network_mode: host`) and leaves `--no-announce` off:

```
curl -O https://raw.githubusercontent.com/rallegretti/PlanCraft/v0.11.1/docker/compose.host.yaml
docker compose -f compose.host.yaml up -d
```

It takes the same `.env` settings (`PLANCRAFT_VERSION` is still required), the same volumes and the same container name, so run one or the other, never both. Use it when:

- the machine runs Linux (Docker Desktop on Mac and Windows doesn't support host networking), and
- the people who connect are on the same local network (announcements don't cross routers or VPNs), and
- you accept less isolation: the server listens on the machine's own network with no port mapping, so `SERVER_PORT` sets the port the server itself uses, and nothing else on the machine may use it.

Otherwise stay with `compose.yaml` and tell people the address. Without Compose, the same thing is `--network host` on `docker run`, with `-p` and `--hostname` left out and `--port 47340` after the image name: `docker run ... ghcr.io/rallegretti/plancraft-server:v0.11.1 /plans --config /config --port 47340`.

## Settings

All optional. With Compose, put them in a file named `.env` next to `compose.yaml`, then `docker compose up -d` again. With `docker run`, pass the `PLANCRAFT_*` ones as `-e NAME=value` and change the `-p` ports.

| Setting (.env) | `docker run` | Default | What it does |
|---|---|---|---|
| `PLANCRAFT_VERSION` | image tag | required | The release to run, for example `v0.11.1`. Must match the desktop app everyone uses: the protocol versions have to match. |
| `ADMIN_USER` | `PLANCRAFT_ADMIN_USER` | `admin` | First admin's name. **Very first start only.** |
| `ADMIN_PASSWORD` | `PLANCRAFT_ADMIN_PASSWORD` | none | First admin's password, 8 or more characters. **Very first start only**; changing it later does nothing. |
| (see below) | `PLANCRAFT_ADMIN_PASSWORD_FILE` | none | Path inside the container of a file holding that password. Preferred; wins if both are set. |
| `SERVER_PORT` | `-p ____:47340` | `47340` | Port for PlanCraft on this machine. |

With no password given and no users yet, the container prints how to add an admin and exits. In Compose, to read the password from a file instead of `.env`, mount it and set `PLANCRAFT_ADMIN_PASSWORD_FILE` under `environment`.

## Users

Four roles, the same as PlanCraft's:

| Role | Can |
|---|---|
| none | see nothing: the plan isn't listed and can't be opened |
| viewer | open plans and watch changes live, read-only |
| editor | also change plans |
| admin | do what an editor does, and manage people from their own PlanCraft (**Open from Server > Manage People…**, in versions after v0.11.1) or with the commands below |

A role applies to every plan, or to one plan with `--plan`, which overrides it for that plan. So `none` as the base role plus `editor` for one plan gives someone access to just that plan. Plan names in `--plan` are matched ignoring upper and lower case, and the rule follows the file name: if the plan file is renamed, the rule no longer applies to it.

From PlanCraft (versions after v0.11.1), an admin uses **Open from Server > Manage People…** and anyone can use **Change Password…**. From the command line:

```
docker exec -it plancraft plancraft-server user add ana --role editor --config /config
docker exec -it plancraft plancraft-server user passwd ana --config /config
docker exec -it plancraft plancraft-server user role ana none --plan "Budget.plancraft" --config /config
docker exec -it plancraft plancraft-server user remove ana --config /config
docker exec plancraft plancraft-server user list --config /config
```

Compose and `docker run` both name the container `plancraft`, so these work either way. Changes apply straight away; no restart.

## Putting plans on the server

From PlanCraft (versions after v0.11.1), an editor puts a plan on the server with **File > Move to Server…**. In v0.11.1 the app only opens plans from a server, so use the command line below. The server shares every `.plancraft` file in its plans volume and rereads it each time someone opens **File > Open from Server**.

- **Command line:** this writes the file as the server's own user, so it can save to it:
  ```
  docker exec -i plancraft sh -c 'cat > /plans/.incoming && mv -n /plans/.incoming "/plans/My Plan.plancraft"' < "My Plan.plancraft"
  ```
  The copy goes to a hidden temporary name first, so nobody can open a half-copied plan. `mv -n` never overwrites: if a plan with that name is already on the server, it stays as it is and the new copy is left as `/plans/.incoming`. Use another name then.

After adding a plan, close your own copy and work from the server's. There's no Save for server plans: every change is written to a journal on disk the moment it's made and into the plan file within a minute, and everyone with the plan open sees it live.

## Updating

PlanCraft Server and the desktop app must be the same version, so update both together.

Download the new release's `compose.yaml` (the new version in the address, as in the quick start), set `PLANCRAFT_VERSION` in `.env` to the same version, then:

```
docker compose pull && docker compose up -d
```

With `docker run`: pull the new version, stop the old container, remove it and run the `docker run` command again with the new version in the image name. Stop first and let it finish: stopping saves every plan, and `docker rm -f` would kill the server without that.

```
docker pull ghcr.io/rallegretti/plancraft-server:NEW-VERSION
docker stop plancraft
docker rm plancraft
```

Your data is in the volumes and stays.

## Key fingerprint

Everyone who connects for the first time should check the server's key fingerprint against the real one. Read it with either of these:

```
docker logs plancraft
docker exec plancraft plancraft-server fingerprint --config /config
```

The first shows it in the startup lines. The second works any time, without a restart.

## Backups

Everything lives in two volumes. `plancraft-config` holds the server's key and users: lose the key and every PlanCraft app warns that the server looks different. Never share it.

Stop the server first. A running server is still writing journals, and a copy taken mid-write can be unusable. Stopping saves every plan.

```
docker stop plancraft
docker run --rm -v plancraft-plans:/plans -v plancraft-config:/config \
  -v "$PWD":/backup debian:bookworm-slim tar czf /backup/plancraft-backup.tgz /plans /config
docker start plancraft
```

## Using folders instead of volumes

To keep the data in folders you choose, replace each volume with a folder path (for example `-v /srv/plancraft/plans:/plans`). The container runs as user 1000, so the folders must belong to it: `sudo chown -R 1000:1000 /srv/plancraft`. On Fedora, RHEL and other SELinux systems, add `:z` (lowercase) to each folder mount (`/srv/plancraft/plans:/plans:z`). Lowercase matters: uppercase `:Z` would label each folder for one container only, which locks out any other container (or a second server) that shares it.

## Security notes

- Keep 47340 off the internet: don't forward it on your router. For access from outside, use a VPN such as Tailscale.
- There is no default password. Remove `ADMIN_PASSWORD` from `.env` after the first start; it does nothing then.

## Troubleshooting

| Symptom | Cause and fix |
|---|---|
| `port is already allocated` | Something else uses the port. Change `SERVER_PORT`. |
| `Nobody can sign in yet` in `docker logs plancraft` | The config volume has no users and no first-admin password was given, so the container exited. Add an admin with `docker run --rm -it -v plancraft-config:/config ghcr.io/rallegretti/plancraft-server:v0.11.1 user add NAME --role admin --config /config` (your version in place of `v0.11.1`), then start the container again. |
| `Permission denied` in a log | Folders instead of volumes: `chown -R 1000:1000` them, and add `:z` (lowercase) on SELinux systems. |
| Portainer re-pull fails | You built the image yourself (`plancraft-server:local`); re-pull only works for the ghcr.io images. |

Logs: `docker logs plancraft` (or `docker compose logs`).
