#!/bin/sh
set -eu
cd "$(dirname "$0")"
dist=${ATOM3D_DIST_DIR:-dist}
mkdir -p "$dist/pkg" "$dist/samples"
cp web/viewer.css web/xyz-worker.js web/trajectory-worker.js web/sample-fetch.js web/snapshot-cache.js "$dist/"
lane() {
  feature=$1
  output=$2
  shift 2
  cargo build --locked --release --target wasm32-unknown-unknown --features "$feature" "$@"
  wasm-bindgen --target web --no-typescript --out-dir "$dist/pkg" --out-name "$output" \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/atom3d_viewer.wasm"
}
# Preserve speed-optimized scientific Worker code; favor transfer size for the UI.
if [ "${ATOM3D_IMAGE_UI:-1}" = 1 ]; then
  CARGO_PROFILE_RELEASE_OPT_LEVEL=${ATOM3D_UI_OPT_LEVEL:-s} lane wasm-ui,png-ui atom3d "$@"
  cp web/image-export-ui.js "$dist/"
else
  CARGO_PROFILE_RELEASE_OPT_LEVEL=${ATOM3D_UI_OPT_LEVEL:-s} lane wasm-ui atom3d "$@"
  rm -f "$dist/image-export-ui.js" "$dist/image-export-ui.js.gz"
fi
# Latest Chrome is the target. Only the parser lanes use SIMD newline scanning.
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=+simd128" lane wasm-structure structure "$@"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=+simd128" lane wasm-trajectory trajectory "$@"
lane wasm-density density "$@"
# Independent lazy interface lane: no renderer, volume or bond pipeline.
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-C target-feature=+simd128" lane wasm-interface interface --no-default-features
cp web/interface-worker.js "$dist/"
CARGO_PROFILE_RELEASE_OPT_LEVEL=s lane wasm-interface-ui interface_ui --no-default-features
# The encoder is a separate on-demand lane, never linked into the viewer entry.
lane wasm-image image_export --no-default-features
cp web/image-export-worker.js "$dist/"
# Binaryen is a pinned build tool, not a shipped JS dependency. Size-tune
# the entry and speed-tune the parsers without relaxing floating point rules.
optimizer=${WASM_OPT:-./tools/node_modules/.bin/wasm-opt}
if [ -x "$optimizer" ]; then
  optimize_wasm() {
    module=$1
    mode=$2
    shift 2
    "$optimizer" "$dist/pkg/${module}_bg.wasm" "$mode" --enable-bulk-memory \
      --enable-reference-types --enable-sign-ext --enable-multivalue --strip-dwarf "$@" \
      -o "$dist/pkg/${module}_bg.wasm.opt"
    mv "$dist/pkg/${module}_bg.wasm.opt" "$dist/pkg/${module}_bg.wasm"
  }
  optimize_wasm atom3d -Oz
  optimize_wasm structure -O3 --enable-simd
  optimize_wasm trajectory -O3 --enable-simd
  optimize_wasm interface -O3 --enable-simd
  optimize_wasm interface_ui -Oz
fi
# Optional on-demand solver: verify the pinned asset pair and carry its notices.
if [ -d tools/node_modules/@spglib/moyo-wasm ]; then
  python3 benchmarks/package_moyo.py "$dist"
  cp web/symmetry-worker.js "$dist/"
else
  rm -f "$dist/symmetry-worker.js" "$dist/symmetry-worker.js.gz"
fi
# Strip disabled controls and omit its runtime entirely.
if grep -q '^export class DensityVolume' "$dist/pkg/density.js"; then
  cp web/density-worker.js "$dist/"
else
  rm -f "$dist/density-worker.js" "$dist/pkg/density.js" "$dist/pkg/density_bg.wasm" \
    "$dist/density-worker.js.gz" "$dist/pkg/density.js.gz" "$dist/pkg/density_bg.wasm.gz"
fi
python3 - "$dist" <<'PY'
from pathlib import Path
import re
import sys

out = Path(sys.argv[1])
exports = (out / "pkg" / "structure.js").read_text(encoding="utf-8")
if (out / "pkg" / "density.js").is_file():
    exports += (out / "pkg" / "density.js").read_text(encoding="utf-8")
html = Path("web/index.html").read_text(encoding="utf-8")
for feature, export in (("bond-inference", "BondSnapshot"), ("charge-density", "DensityVolume"), ("symmetry", None), ("png-ui", None)):
    rule = rf"^[ \t]*<!-- feature:{feature} -->\n(.*?)^[ \t]*<!-- end-feature:{feature} -->\n"
    asset = "image-export-ui.js" if feature == "png-ui" else "symmetry-worker.js"
    enabled = (out / asset).is_file() if export is None else re.search(rf"^export class {export}\b", exports, flags=re.M)
    html, count = re.subn(rule, r"\1" if enabled else "", html, flags=re.M | re.S)
    if count != (2 if feature == "png-ui" else 1):
        raise SystemExit(f"expected one markup region: {feature}")
(out / "index.html").write_text(html, encoding="utf-8")
PY
cp web/samples/* "$dist/samples/"
python3 benchmarks/generate_sample_grid.py "$dist/samples/carbon-grid.xyz"
python3 benchmarks/prepare_startup_assets.py "$dist"
if [ "${ATOM3D_IMAGE_UI:-1}" = 1 ]; then
  node tools/compress-ui.mjs "$dist/pkg/atom3d_bg.wasm"
  test "$(wc -c < "$dist/pkg/atom3d_bg.wasm.gz")" -lt 220000
fi
