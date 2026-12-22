#!/bin/sh
# Local rehearsal only: no root, no systemd edits, no production connections.
set -eu
bindir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
pingap=$(realpath "${1:?usage: rehearse.sh PINNED_PINGAP_BINARY UI_WASM [port]}")
wasm=$(realpath "${2:?supply a built .wasm alongside a .wasm.gz}")
port=${3:-18443}
case "$port" in ''|*[!0-9]*) exit 2;; esac
test "$port" -ge 1024 && test "$port" -le 65535 || exit 2
test -s "$wasm.gz"
work=$(mktemp -d)
pid=
cleanup() {
  code=$?
  trap - EXIT
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  if [ "$code" -ne 0 ]; then tail -35 "$work/service.log" 2>/dev/null || true; fi
  rm -rf "$work"
  exit "$code"
}
trap cleanup EXIT
trap 'exit 130' INT HUP TERM
cd "$work"
mkdir -p cert site/.releases/one/pkg site/.releases/two/pkg site/.well-known/acme-challenge
printf '<!doctype html><a href="/atom-3d/">atom-3d</a>\n' > site/index.html
printf '<!doctype html><p>release-one</p>\n' > site/.releases/one/index.html
printf '<!doctype html><p>release-two</p>\n' > site/.releases/two/index.html
cp "$wasm" site/.releases/one/pkg/atom3d_bg.wasm
cp "$wasm.gz" site/.releases/one/pkg/atom3d_bg.wasm.gz
cp -a site/.releases/one/pkg/. site/.releases/two/pkg/
python3 - <<'PY'
from pathlib import Path
from random import Random
data = Random(1801).randbytes(256 * 1024)
for rev in ("one", "two"):
    Path(f"site/.releases/{rev}/sample.xyz").write_bytes(data)
PY
ln -s .releases/one site/atom-3d
printf 'local-acme-token\n' > site/.well-known/acme-challenge/preflight
printf 'not a public file\n' > outside.txt
ln -s ../outside.txt site/private-symlink.txt
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 2 -subj '/CN=Local preflight original' \
  -addext 'subjectAltName=IP:127.0.0.1' -keyout cert/key.pem -out cert/cert.pem >/dev/null 2>&1
cp cert/cert.pem cert/old-trust.pem
python3 - "$bindir/pingap.toml.template" "$port" <<'PY'
import sys
from pathlib import Path
root=Path.cwd()
text=Path(sys.argv[1]).read_text()
for name,value in dict(
    HTTPS_BIND=f"127.0.0.1:{sys.argv[2]}", CERTIFICATE=root/"cert/cert.pem",
    PRIVATE_KEY=root/"cert/key.pem", DOCUMENT_ROOT=root/"site", CERT_SCAN_INTERVAL="1s",
).items():
    text=text.replace(f"@{name}@",str(value))
Path("rehearsal.toml").write_text(text)
PY
"$pingap" --conf rehearsal.toml --strict --test
"$pingap" --conf rehearsal.toml --strict --autoreload --threads 1 > service.log 2>&1 &
pid=$!
url="https://127.0.0.1:$port"
get() { curl -fsS --cacert cert/old-trust.pem --max-time 5 "$@"; }
for _ in $(seq 1 25); do get "$url/" -o root.body 2>/dev/null && break; sleep .2; done
grep -q 'href="/atom-3d/"' root.body
get "$url/atom-3d/" | grep -q release-one
get --compressed -H 'Accept-Encoding: gzip' -D wasm.headers "$url/atom-3d/pkg/atom3d_bg.wasm" -o decoded.wasm
grep -qi '^content-type: application/wasm' wasm.headers
grep -qi '^content-encoding: gzip' wasm.headers
grep -qi '^vary:.*accept-encoding' wasm.headers
cmp decoded.wasm "$wasm"
get -I "$url/atom-3d/pkg/atom3d_bg.wasm" > head.headers
grep -qi '^content-type: application/wasm' head.headers
get -H 'Accept-Encoding: identity' -H 'Range: bytes=16-63' -D range.headers "$url/atom-3d/sample.xyz" -o range.body
grep -qiE '^HTTP/.* 206' range.headers
grep -qi '^content-range: bytes 16-63/' range.headers
dd if=site/.releases/one/sample.xyz bs=1 skip=16 count=48 status=none | cmp - range.body
# Pin the buffered/streamed cutoff: the stream branch must also send 206
# and stop exactly at the inclusive end byte.
for length in 65536 65537; do
  start=123
  end=$((start + length - 1))
  get -H 'Accept-Encoding: identity' -H "Range: bytes=$start-$end" \
    --max-filesize "$length" -D boundary.headers "$url/atom-3d/sample.xyz" -o boundary.body
  grep -qiE '^HTTP/.* 206' boundary.headers
  tr -d '\r' < boundary.headers | grep -Fxiq "content-range: bytes $start-$end/262144"
  if grep -qi '^content-encoding:' boundary.headers; then
    tr -d '\r' < boundary.headers | grep -Fxiq 'content-encoding: identity'
  fi
  dd if=site/.releases/one/sample.xyz bs=1 skip="$start" count="$length" status=none | cmp - boundary.body
done
for path in /atom-3d/pkg/missing.wasm /.releases/one/index.html; do
  test "$(curl -sS --cacert cert/old-trust.pem --max-time 5 -o /dev/null -w '%{http_code}' "$url$path")" = 404
done
test "$(curl -sS --cacert cert/old-trust.pem --max-time 5 -o /dev/null -w '%{http_code}' "$url/private-symlink.txt")" = 403
get "$url/.well-known/acme-challenge/preflight" | grep -q local-acme-token
ln -s .releases/two site/staged
# One rename replaces the symlink; the server process is not restarted.
mv -Tf site/staged site/atom-3d
get "$url/atom-3d/" | grep -q release-two
# Reuse the local key and replace only the certificate file to test watched
# renewal. HTTPS requests still perform normal hostname and CA verification.
openssl req -x509 -key cert/key.pem -sha256 -days 2 -subj '/CN=Local preflight renewed' \
  -addext 'subjectAltName=IP:127.0.0.1' -out cert/renewed.pem >/dev/null 2>&1
cp cert/renewed.pem cert/new-trust.pem
mv -f cert/renewed.pem cert/cert.pem
for _ in $(seq 1 40); do
  curl -fsS --cacert cert/new-trust.pem --max-time 2 "$url/atom-3d/" -o renewed.body 2>/dev/null && break
  sleep .25
done
grep -q release-two renewed.body
printf '%s\n' 'PASS: HTTPS, static UI, gzip WASM byte equality, Range (including streaming cutoff)/HEAD/404, symlink boundary, ACME path, atomic publish and certificate reload.'
