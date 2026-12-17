#!/bin/sh
set -eu

PUID="${PUID:-65532}"
PGID="${PGID:-65532}"

case "$PUID" in
    ''|*[!0-9]*)
        echo "filemanager: PUID must be numeric (got '$PUID')" >&2
        exit 1
        ;;
esac
case "$PGID" in
    ''|*[!0-9]*)
        echo "filemanager: PGID must be numeric (got '$PGID')" >&2
        exit 1
        ;;
esac

# An explicit Docker user cannot chown; honor it and leave filesystem setup to
# the operator.
if [ "$(id -u)" -ne 0 ]; then
    exec /usr/local/bin/filemanager "$@"
fi

data=""
want_data=0
for arg in "$@"; do
    if [ "$want_data" -eq 1 ]; then
        data="$arg"
        want_data=0
        continue
    fi
    case "$arg" in
        -d|--data) want_data=1 ;;
        -d=*|--data=*) data="${arg#*=}" ;;
    esac
done
data="${data:-/data}"

mkdir -p "$data"
# Only the mount root needs fixing: the server itself runs as PUID:PGID, so
# files and folders it creates inherit that owner. Recursing would make startup
# slow and rewrite ownership across a potentially large data set.
chown "$PUID:$PGID" "$data"

exec su-exec "$PUID:$PGID" /usr/local/bin/filemanager "$@"
