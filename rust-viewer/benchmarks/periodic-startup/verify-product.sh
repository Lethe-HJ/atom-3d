#!/bin/sh
set -eu
test "$(uname -s)" = Darwin
test -f deep-finished
work="$PWD"
mkdir active
server=
cleanup() { test -z "$server" || kill "$server" 2>/dev/null || :; rmdir "$work/active" || :; }
trap cleanup EXIT
python3 -u server.py > product-port 2>> server.log & server=$!
for n in $(seq 1 50); do test ! -s product-port || break; sleep .1; done
origin="http://127.0.0.1:$(cat product-port)"
product_runner=${ATOM3D_PRODUCT_RUNNER:?absolute path to untouched smoke_chrome.mjs}
export ATOM3D_NATIVE_CHROME=1
unset ATOM3D_HEADED ATOM3D_CHROME_HEADED ATOM3D_BRING_TO_FRONT ATOM3D_PERIOD_PHASES
chrome='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
for i in $(seq 1 10); do
 if [ $((i%2)) = 1 ]; then order='r4 b1'; else order='b1 r4'; fi
 for v in $order; do
  name="product-$v-$i"; echo "$name"
  ATOM3D_PERIODIC=1 ATOM3D_TEST_URL="$origin/$v/" node "$product_runner" "$chrome" >"logs/$name.log" 2>&1
 done
done
touch product-periodic-finished
au=${ATOM3D_AU_FIXTURE:?pinned 11,222,395-row Au XYZ}
echo "c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f  $au" | shasum -a 256 -c
for v in b1 r4; do
 name="product-au-$v"; echo "$name"
 ATOM3D_EXPECTED_ROWS=11222395 ATOM3D_BOND_SCALE=1 ATOM3D_TEST_URL="$origin/$v/" node "$product_runner" "$chrome" "$au" >"logs/$name.log" 2>&1
done
touch product-au-finished
