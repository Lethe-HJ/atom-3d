#!/bin/sh
set -eu
test "$(uname -s)" = Darwin
work="$PWD"
mkdir active
server=
cleanup() { test -z "$server" || kill "$server" 2>/dev/null || :; rmdir "$work/active" || :; }
trap cleanup EXIT
python3 -u server.py > port 2>server.log & server=$!
for n in $(seq 1 50); do test ! -s port || break; sleep .1; done
origin="http://127.0.0.1:$(cat port)"
export ATOM3D_NATIVE_CHROME=1 ATOM3D_PERIODIC=1 ATOM3D_PERIOD_PHASES=1
unset ATOM3D_HEADED ATOM3D_CHROME_HEADED ATOM3D_BRING_TO_FRONT
chrome='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
runner="$work/runner/rust-viewer/benchmarks/smoke_chrome.mjs"
for mode in outer deep; do
 for i in 1 2 3 4 5 6; do
  case $((i%4)) in
   0) order='r4 b1 r3 r1';;
   1) order='b1 r1 r3 r4';;
   2) order='r4 r3 r1 b1';;
   3) order='r1 r4 b1 r3';;
  esac
  for v in $order; do
   if [ "$mode" = deep ]; then route="$v-trace"; else route="$v"; fi
   name="$mode-$v-$i"
   if [ -f "logs/$name.ok" ]; then continue; fi
   echo "$name"
   ATOM3D_TEST_URL="$origin/$route/" node "$runner" "$chrome" >"logs/$name.log" 2>&1
   touch "logs/$name.ok"
  done
 done
 touch "$mode-finished"
done
