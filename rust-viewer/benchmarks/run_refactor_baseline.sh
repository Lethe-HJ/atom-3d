#!/bin/sh
# Usage: ATOM3D_TEST_URL=... ATOM3D_SOURCE_SHA=... ATOM3D_ARTIFACT_SHA=...
#     sh benchmarks/run_refactor_baseline.sh OUTPUT AU.xyz EXACT10M.xyz CHGCAR trajectory.extxyz [repeats]
set -eu
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
out=${1:?output directory}; au=${2:?published Au file}; exact=${3:?exact synthetic file}
density=${4:?silicon CHGCAR}; trajectory=${5:?prepared Cambridge trajectory}
rep=${6:-5}
test "$rep" -ge 5
: "${ATOM3D_TEST_URL:?versioned HTTPS URL}"
: "${ATOM3D_SOURCE_SHA:?source revision}"
: "${ATOM3D_ARTIFACT_SHA:?expected SHA-256 of pkg/atom3d_bg.wasm}"
chrome=${ATOM3D_CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}
test -x "$chrome"
test "$(uname -s)" = Darwin
mkdir "$out"
sha() { shasum -a 256 -- "$1" | awk '{print $1}'; }
curl -fLsS --max-time 45 "${ATOM3D_TEST_URL%/}/pkg/atom3d_bg.wasm" -o "$out/app.wasm"
test "$(sha "$out/app.wasm")" = "$ATOM3D_ARTIFACT_SHA"
rm "$out/app.wasm"
{
 printf '%s  shipped-wasm\n' "$ATOM3D_ARTIFACT_SHA"
 shasum -a 256 -- "$au" "$exact" "$density" "$trajectory"
 shasum -a 256 "$here"/smoke_chrome.mjs "$here"/baseline_metrics.mjs "$0"
} > "$out/manifest.sha256"
au_sha=$(sha "$au"); exact_sha=$(sha "$exact"); density_sha=$(sha "$density"); trajectory_sha=$(sha "$trajectory")
test "$au_sha" = c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f
test "$exact_sha" = 953f02d6e07aa3857ca6397da55e05e3c8d3ef34f437769a751a8c85ef9efbe9
test "$density_sha" = 9591e79afab3bac0e9d10b18b19890baf733e4ebd428fd5bfec8c7e0d9e2c427
export ATOM3D_NATIVE_CHROME=1
unset ATOM3D_HEADED ATOM3D_MANUAL_FOREGROUND
export ATOM3D_TEST_URL ATOM3D_ARTIFACT_SHA ATOM3D_SOURCE_SHA
run() {
  tag=$1; shift
  printf '%s\n' "$tag"
  env ATOM3D_BASELINE_RESULT="$out/$tag.json" "$@" > "$out/$tag.log" 2>&1
  node -e 'if (require(process.argv[1]).surfaceMode !== "native-headless") process.exit(1)' "$(cd "$out" && pwd)/$tag.json"
}
# Test the real large file first. Do not combine independent timing scenarios.
n=1
while [ "$n" -le "$rep" ]; do
  run "au-$n" ATOM3D_FIXTURE_SHA="$au_sha" ATOM3D_EXPECTED_ROWS=11222395 ATOM3D_BOND_SCALE=1 node "$here/smoke_chrome.mjs" "$chrome" "$au"
  n=$((n+1))
done
n=1
while [ "$n" -le "$rep" ]; do
  run "synthetic-$n" ATOM3D_FIXTURE_SHA="$exact_sha" node "$here/smoke_chrome.mjs" "$chrome" "$exact"
  run "periodic-$n" ATOM3D_FIXTURE_SHA="$(sha "$here/../../public/structures/LiFePO4.json")" ATOM3D_PERIODIC=1 node "$here/smoke_chrome.mjs" "$chrome"
  run "density-$n" ATOM3D_FIXTURE_SHA="$density_sha" ATOM3D_DENSITY_FILE="$density" node "$here/smoke_chrome.mjs" "$chrome"
  run "trajectory-$n" ATOM3D_FIXTURE_SHA="$trajectory_sha" ATOM3D_REAL_TRAJECTORY="$trajectory" node "$here/smoke_chrome.mjs" "$chrome"
  n=$((n+1))
done
mkdir "$out/visual"
run visual ATOM3D_FIXTURE_SHA="$density_sha" ATOM3D_DENSITY_FILE="$density" ATOM3D_DENSITY_PIXELS="$out/visual" ATOM3D_DENSITY_SAMPLE=1 node "$here/smoke_chrome.mjs" "$chrome"
