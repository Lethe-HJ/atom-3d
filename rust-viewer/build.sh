#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release --target wasm32-unknown-unknown "$@"
dist=${ATOM3D_DIST_DIR:-dist}
mkdir -p "$dist/pkg" "$dist/samples"
cp web/viewer.css web/xyz-worker.js web/trajectory-worker.js web/sample-fetch.js web/snapshot-cache.js "$dist/"
wasm-bindgen --target web --no-typescript --out-dir "$dist/pkg" --out-name atom3d \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/atom3d_viewer.wasm"
# wasm-bindgen's generated public classes are authoritative for this build.
# Strip disabled controls (rather than hiding them) and omit its Worker file.
if grep -q '^export class DensityVolume' "$dist/pkg/atom3d.js"; then
  cp web/density-worker.js "$dist/"
else
  rm -f "$dist/density-worker.js"
fi
python3 - "$dist" <<'PY'
from pathlib import Path
import re
import sys

out = Path(sys.argv[1])
exports = (out / "pkg" / "atom3d.js").read_text(encoding="utf-8")
html = Path("web/index.html").read_text(encoding="utf-8")
for feature, export in (("bond-inference", "BondSnapshot"), ("charge-density", "DensityVolume")):
    rule = rf"^[ \t]*<!-- feature:{feature} -->\n(.*?)^[ \t]*<!-- end-feature:{feature} -->\n"
    enabled = re.search(rf"^export class {export}\b", exports, flags=re.M)
    html, count = re.subn(rule, r"\1" if enabled else "", html, flags=re.M | re.S)
    if count != 1:
        raise SystemExit(f"expected one markup region: {feature}")
(out / "index.html").write_text(html, encoding="utf-8")
PY
cp web/samples/* "$dist/samples/"
python3 benchmarks/generate_sample_grid.py "$dist/samples/carbon-grid.xyz"
