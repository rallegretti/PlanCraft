#!/bin/sh
# Starts PlanCraft Server in a container.
#
# PlanCraft Server won't start with nobody able to sign in, so on the very first start (no users
# yet) this creates an admin: PLANCRAFT_ADMIN_USER (default "admin") with PLANCRAFT_ADMIN_PASSWORD
# (default "plancraft"). Once any user exists both are ignored. The status page makes anyone
# signed in with the default password change it before doing anything else.
#
# Any other command runs plancraft-server as given, e.g. `user list --config /config`.
set -eu
CONFIG_DIR="${PLANCRAFT_CONFIG:-/config}"
ADMIN_USER="${PLANCRAFT_ADMIN_USER:-admin}"
ADMIN_PASSWORD="${PLANCRAFT_ADMIN_PASSWORD:-plancraft}"

if [ "${1:-}" = "/plans" ]; then
  if plancraft-server user list --config "$CONFIG_DIR" | grep -q '^No users yet\.$'; then
    printf '%s\n' "$ADMIN_PASSWORD" \
      | plancraft-server user add "$ADMIN_USER" --role admin --password-stdin --config "$CONFIG_DIR"
    echo "First start: created admin '$ADMIN_USER'."
    if [ "$ADMIN_PASSWORD" = "plancraft" ]; then
      echo "Its password is the default, 'plancraft'. Sign in to the status page (https://THIS-MACHINE:8443)"
      echo "and change it now: until you do, anyone on your network can sign in as admin."
    fi
  fi
fi

exec plancraft-server "$@"
