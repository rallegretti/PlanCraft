#!/bin/sh
# Starts PlanCraft Server in a container.
#
# PlanCraft Server won't start with nobody able to sign in. On the very first start (no users yet)
# this creates the first admin, but only if you gave it a password:
#   PLANCRAFT_ADMIN_PASSWORD_FILE  path of a file holding the password (preferred; use a Docker secret)
#   PLANCRAFT_ADMIN_PASSWORD       the password itself
#   PLANCRAFT_ADMIN_USER           the admin's name (default "admin")
# The password needs at least 8 characters. There is no default password. With no password given
# and no users, this prints how to add an admin and exits. Once any user exists all three are
# ignored. They are unset before the server starts, so the server never has them in its environment.
#
# Any other command runs plancraft-server as given, e.g. `user list --config /config`.
set -eu
CONFIG_DIR="${PLANCRAFT_CONFIG:-/config}"
ADMIN_USER="${PLANCRAFT_ADMIN_USER:-admin}"
ADMIN_PASSWORD_FILE="${PLANCRAFT_ADMIN_PASSWORD_FILE:-}"
ADMIN_PASSWORD="${PLANCRAFT_ADMIN_PASSWORD:-}"
VERSION="${PLANCRAFT_IMAGE_VERSION:-VERSION}"
unset PLANCRAFT_ADMIN_USER PLANCRAFT_ADMIN_PASSWORD_FILE PLANCRAFT_ADMIN_PASSWORD

if [ "${1:-}" = "/plans" ]; then
  if plancraft-server user list --config "$CONFIG_DIR" | grep -q '^No users yet\.$'; then
    if [ -n "$ADMIN_PASSWORD_FILE" ]; then
      if [ ! -r "$ADMIN_PASSWORD_FILE" ]; then
        echo "PLANCRAFT_ADMIN_PASSWORD_FILE is set but '$ADMIN_PASSWORD_FILE' can't be read." >&2
        exit 1
      fi
      IFS= read -r ADMIN_PASSWORD < "$ADMIN_PASSWORD_FILE" || true
    fi
    if [ -z "$ADMIN_PASSWORD" ]; then
      cat >&2 <<MSG
Nobody can sign in yet: there are no users, and no first-admin password was given.

Either set PLANCRAFT_ADMIN_PASSWORD_FILE (preferred) or PLANCRAFT_ADMIN_PASSWORD, at least
8 characters, and start again, or add an admin yourself:

  docker run --rm -it -v plancraft-config:/config ghcr.io/rallegretti/plancraft-server:$VERSION user add NAME --role admin --config /config
MSG
      exit 1
    fi
    if ! printf '%s\n' "$ADMIN_PASSWORD" \
      | plancraft-server user add "$ADMIN_USER" --role admin --password-stdin --config "$CONFIG_DIR"; then
      echo "Could not create the first admin '$ADMIN_USER'. The password needs at least 8 characters." >&2
      exit 1
    fi
    echo "First start: created admin '$ADMIN_USER'."
  fi
fi
unset ADMIN_PASSWORD ADMIN_PASSWORD_FILE

exec plancraft-server "$@"
