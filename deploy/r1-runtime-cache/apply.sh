#!/bin/sh
# Scope: exactly one immutable release prefix. Never change stable, samples or TLS.
set -eu
cfg=${1:?host nginx.conf mounted into the container}
container=${2:?project nginx container}
slug=${3:?immutable version slug}
case "$slug" in ''|*[!a-zA-Z0-9-]*) exit 2;; esac
umask 077
work=$(mktemp -d)
candidate=/etc/nginx/atom3d-nginx-preflight.conf
backup="$cfg.before-cache-$slug"
modified=0
cleanup() {
  code=$?
  trap - EXIT
  if [ "$modified" -eq 1 ]; then
    cat "$backup" > "$cfg"
    docker exec "$container" nginx -s reload || true
  fi
  rm -rf "$work"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' HUP INT TERM
cp "$cfg" "$work/original"
python3 - "$work/original" "$work/new" "$slug" <<'PY'
from pathlib import Path
import sys
src,dst,slug=sys.argv[1:]
s=Path(src).read_text()
anchor='        location ^~ /atom-3d/ { try_files $uri $uri/ =404; }'
route=f'        location ^~ /atom-3d/versions/{slug}/ {{'
if route in s:
    raise SystemExit('cache route already present; inspect instead of duplicating')
if s.count(anchor)!=1:
    raise SystemExit('expected route not found once; no change')
block=route+'''
            try_files $uri $uri/ =404;
            add_header X-Content-Type-Options nosniff always;
            add_header Cache-Control "public, max-age=31536000, immutable";
        }
'''
Path(dst).write_text(s.replace(anchor,block+anchor,1))
PY
# Validate off-path in a throwaway read-only container of the same image.
# No ports or network; reuse the mounted site and certs without writing to them.
image=$(docker inspect --format '{{.Image}}' "$container")
container_user=$(docker inspect --format '{{.Config.User}}' "$container")
test -n "$container_user"
docker run --rm --pull never --read-only --network none --user "$container_user" --volumes-from "$container:ro" \
  --tmpfs /tmp:rw,nosuid,noexec,size=24m,mode=1777 \
  --mount "type=bind,source=$work/new,destination=$candidate,readonly" \
  --entrypoint /usr/sbin/nginx "$image" -t -c "$candidate"
cmp -s "$cfg" "$work/original"
test ! -e "$backup"
cp -p "$cfg" "$backup"
modified=1
# Preserve the inode of the mounted config file.
cat "$work/new" > "$cfg"
docker exec "$container" nginx -t
docker exec "$container" nginx -s reload
modified=0
printf 'Changed only version prefix: %s\n' "$slug"
