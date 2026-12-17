#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --target wasm32-unknown-unknown
mkdir -p dist/pkg
cp web/index.html web/viewer.css web/xyz-worker.js web/trajectory-worker.js web/density-worker.js web/sample-fetch.js web/snapshot-cache.js dist/
wasm-bindgen --target web --no-typescript --out-dir dist/pkg --out-name atom3d \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/atom3d_viewer.wasm"
mkdir -p dist/samples
cp web/samples/* dist/samples/
python3 benchmarks/generate_sample_grid.py dist/samples/carbon-grid.xyz
