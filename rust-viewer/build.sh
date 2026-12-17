#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --target wasm32-unknown-unknown
mkdir -p dist/pkg
cp web/index.html web/viewer.css web/xyz-worker.js web/trajectory-worker.js dist/
wasm-bindgen --target web --no-typescript --out-dir dist/pkg --out-name atom3d \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/atom3d_viewer.wasm"
