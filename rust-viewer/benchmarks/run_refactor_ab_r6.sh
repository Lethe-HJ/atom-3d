#!/bin/sh
# Run with sh on the benchmark Mac; old/new must serve the pinned build files
# with identical Cache-Control headers. Use localhost with two immutable roots
# for timing and a same-origin /atom-3d/sample-data/v1/CHGCAR-pyrho-Si.vasp.
# Set ATOM3D_OLD_URL, ATOM3D_NEW_URL, ATOM3D_OLD_DIST and ATOM3D_NEW_DIST.
# Usage: sh run_refactor_ab_r6.sh OUT AU EXACT SI TRAJECTORY
set -eu
out=${1:?output directory (new)}; au=${2:?real Au XYZ}; exact=${3:?exact 10M XYZ}
density=${4:?silicon CHGCAR}; trajectory=${5:?prepared Cambridge trajectory}
: "${ATOM3D_OLD_URL:?old version root}" "${ATOM3D_NEW_URL:?candidate version root}"
: "${ATOM3D_OLD_DIST:?verified old site directory}" "${ATOM3D_NEW_DIST:?verified new site directory}"
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
chrome=${ATOM3D_CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}
old_source=b7d690c60628cc272f40a2e72890909a9e16888c
new_source=6eb1f58b363ba9f944491407b9acf0c6d751bf2e
old_wasm=0178d9ea85e8139bc65b38e3184b02220dc1fd777d20f0942fa04d26fd58894e
new_wasm=7599db769ad38d36ff9e76c4abc55e0ec293a772e4eb3db00c4f990ea83a188a
au_sha=c77ab5e122a20e1a307e41b23313258ffd8f74eb0fb580085529b0efc85c294f
exact_sha=953f02d6e07aa3857ca6397da55e05e3c8d3ef34f437769a751a8c85ef9efbe9
density_sha=9591e79afab3bac0e9d10b18b19890baf733e4ebd428fd5bfec8c7e0d9e2c427
trajectory_sha=8e98bac254c52ec9d939594490a5a29629c6818dd21a5bef0e836d3406cba638
periodic_sha=d5513c3d9ebe1d13a829e0b2f6e31e2e62fcdefe3cd8bd60fbd18c79acd86f90
test "$(uname -s)" = Darwin
test -x "$chrome"
sha() { shasum -a 256 -- "$1" | awk '{print $1}'; }
test "$(sha "$au")" = "$au_sha"
test "$(sha "$exact")" = "$exact_sha"
test "$(sha "$density")" = "$density_sha"
test "$(sha "$trajectory")" = "$trajectory_sha"
mkdir "$out"
mkdir -p "$out/data" "$out/visual/old" "$out/visual/new"
for version in old new; do
  if [ "$version" = old ]; then url=$ATOM3D_OLD_URL; wasm=$old_wasm
  else url=$ATOM3D_NEW_URL; wasm=$new_wasm; fi
  curl -fsS --max-time 45 "${url%/}/pkg/atom3d_bg.wasm" -o "$out/$version.wasm"
  test "$(sha "$out/$version.wasm")" = "$wasm"
  rm "$out/$version.wasm"
  curl -fsS --max-time 45 "${url%/}/samples/LiFePO4.json" -o "$out/$version.crystal"
  test "$(sha "$out/$version.crystal")" = "$periodic_sha"
  rm "$out/$version.crystal"
done
for page in index.html pkg/atom3d.js pkg/atom3d_bg.wasm xyz-worker.js trajectory-worker.js density-worker.js; do
  cache() {
    curl -fsSI --max-time 30 "$1" | tr -d '\r' |
      awk 'tolower($0) ~ /^cache-control:/ {sub(/^[^:]+:[ \t]*/, ""); print}'
  }
  old_cache=$(cache "${ATOM3D_OLD_URL%/}/$page")
  new_cache=$(cache "${ATOM3D_NEW_URL%/}/$page")
  test -n "$old_cache" && test "$old_cache" = "$new_cache" || {
    printf 'Unequal or missing cache policy for %s\n' "$page" >&2; exit 1
  }
done
{
  printf '%s  %s\n' "$old_wasm" old.wasm "$new_wasm" new.wasm "$au_sha" au.xyz \
     "$exact_sha" exact.xyz "$density_sha" CHGCAR "$trajectory_sha" trajectory.extxyz "$periodic_sha" LiFePO4.json
  printf '%s  %s\n' "$(sha "$here/smoke_chrome.mjs")" smoke_chrome.mjs \
    "$(sha "$here/baseline_metrics.mjs")" baseline_metrics.mjs
} > "$out/manifest.sha256"
export ATOM3D_NATIVE_CHROME=1
unset ATOM3D_HEADED ATOM3D_CHROME_HEADED ATOM3D_BRING_TO_FRONT
run() {
  version=$1; name=$2; fixture=$3; shift 3
  if [ "$version" = old ]; then src=$old_source; wasm=$old_wasm; url=$ATOM3D_OLD_URL
  else src=$new_source; wasm=$new_wasm; url=$ATOM3D_NEW_URL; fi
  if [ "$version" = old ]; then dist=$ATOM3D_OLD_DIST; else dist=$ATOM3D_NEW_DIST; fi
  env ATOM3D_TEST_URL="${url%/}/" ATOM3D_TEST_DIST="$dist" ATOM3D_BASELINE_RESULT="$out/data/$version-$name.json" \
    ATOM3D_SOURCE_SHA="$src" ATOM3D_ARTIFACT_SHA="$wasm" ATOM3D_FIXTURE_SHA="$fixture" \
    "$@" > "$out/data/$version-$name.log" 2>&1
}
for scenario in au exact periodic density trajectory; do
  for i in 1 2 3 4 5; do
    if [ $((i % 2)) -eq 0 ]; then order='new old'; else order='old new'; fi
    for v in $order; do
      set -- node "$here/smoke_chrome.mjs" "$chrome"
      case "$scenario" in
        au) run "$v" "au-$i" "$au_sha" ATOM3D_EXPECTED_ROWS=11222395 ATOM3D_BOND_SCALE=1 "$@" "$au" ;;
        exact) run "$v" "exact-$i" "$exact_sha" ATOM3D_EXPECTED_ROWS=10000000 "$@" "$exact" ;;
        periodic) run "$v" "periodic-$i" "$periodic_sha" ATOM3D_PERIODIC=1 "$@" ;;
        density) run "$v" "density-$i" "$density_sha" ATOM3D_DENSITY_FILE="$density" "$@" ;;
        trajectory) run "$v" "trajectory-$i" "$trajectory_sha" ATOM3D_REAL_TRAJECTORY="$trajectory" "$@" ;;
      esac
      printf 'Passed %s %s pair %s\n' "$scenario" "$v" "$i"
    done
  done
done
for v in old new; do
  run "$v" visual "$density_sha" ATOM3D_DENSITY_FILE="$density" ATOM3D_DENSITY_SAMPLE=1 \
    ATOM3D_DENSITY_PIXELS="$out/visual/$v" node "$here/smoke_chrome.mjs" "$chrome"
  run "$v" correctness "$periodic_sha" ATOM3D_BONDS=1 ATOM3D_SAMPLES=1 ATOM3D_TRAJECTORY=1 \
    ATOM3D_EDITOR=1 ATOM3D_EXTXYZ=1 node "$here/smoke_chrome.mjs" "$chrome"
done
run new new-features "$density_sha" ATOM3D_BOND_FEATURE=1 ATOM3D_BOND_PIXELS=1 \
  ATOM3D_SURFACE_PICK=1 ATOM3D_DENSITY_FILE="$density" ATOM3D_DENSITY_RACE=1 \
  ATOM3D_PICK_GUARD=1 ATOM3D_FPS=1 ATOM3D_COMPOSITION=1 ATOM3D_ATOM_DRAG=1 ATOM3D_DRAG_PIXELS=1 ATOM3D_FEATURE_REGISTRY=1 node "$here/smoke_chrome.mjs" "$chrome"
printf '%s\n' '50 paired timing runs and five correctness/visual invocations passed' > "$out/finished"

# Optional matched ExtXYZ edit/export check with the pinned synthetic fixture.
if [ -n "${ATOM3D_V1_EXT_FIXTURE:-}" ]; then
  edit_fixture=$ATOM3D_V1_EXT_FIXTURE
  edit_sha=$(sha "$edit_fixture")
  test "$edit_sha" = 6dbc5a77bbed56caae689494667c31137242bbb86be074baf0ba57e7a34e3203
  for v in old new; do
    run "$v" extxyz-edit "$edit_sha" ATOM3D_EXT_EDIT_FIXTURE="$edit_fixture" \
      ATOM3D_EXT_EDIT_OUTPUT="$out/$v-extxyz-export.extxyz" node "$here/smoke_chrome.mjs" "$chrome"
  done
  cmp "$out/old-extxyz-export.extxyz" "$out/new-extxyz-export.extxyz"
fi
