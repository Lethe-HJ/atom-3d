#!/bin/sh
# Build only the Rust UI/render lane and isolated benchmark page. No release.
set -eu
cd "$(dirname "$0")/.."
dist=${ATOM3D_TEST_DIST:-dist-grid-bench}
mkdir -p "$dist/pkg"
CARGO_PROFILE_RELEASE_OPT_LEVEL=${ATOM3D_UI_OPT_LEVEL:-s} cargo build --locked --release \
  --target wasm32-unknown-unknown --features wasm-ui,bench-full-draw
wasm-bindgen --target web --no-typescript --out-dir "$dist/pkg" --out-name atom3d \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/atom3d_viewer.wasm"
opt=${WASM_OPT:-./tools/node_modules/.bin/wasm-opt}
if [ -x "$opt" ]; then
  input="$dist/pkg/atom3d_bg.wasm"
  "$opt" "$input" -Oz --enable-bulk-memory --enable-reference-types --enable-sign-ext \
    --enable-multivalue --strip-dwarf -o "$input.opt"
  mv "$input.opt" "$input"
fi
cp benchmarks/grid_bench.html src/full_grid_raster.wgsl "$dist/"
printf '%s\n' '<!doctype html><meta charset="utf-8"><title>Grid benchmark bootstrap</title>' >"$dist/index.html"
