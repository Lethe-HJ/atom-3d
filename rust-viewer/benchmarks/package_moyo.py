"""Stage and verify the official pinned Moyo Worker runtime and notices."""
import hashlib
import json
from pathlib import Path
import shutil
import sys

root = Path(__file__).resolve().parents[1]
package = root / "tools/node_modules/@spglib/moyo-wasm"
version = "0.22.3"
hashes = {
    "moyo_wasm.js": "d407370cc1aaf35ff0f2519f448eee58ebfc08bd69d825b22a1088a2e9b8edfc",
    "moyo_wasm_bg.wasm": "4024be64e8429154ac4eaaa86390e29bc69523d91a4ab0a339d74637911e5aa7",
}
meta = json.loads((package / "package.json").read_text())
if meta["version"] != version or meta["name"] != "@spglib/moyo-wasm":
    raise SystemExit("Unexpected Moyo package version")
for name, digest in hashes.items():
    if hashlib.sha256((package / name).read_bytes()).hexdigest() != digest:
        raise SystemExit(f"Moyo asset integrity mismatch: {name}")
notice = root / "web/MOYO-NOTICES.txt"
if not notice.read_text(encoding="utf8").startswith(f"@spglib/moyo-wasm {version}\n"):
    raise SystemExit("Missing notices for pinned Moyo package")
output = Path(sys.argv[1]) / "symmetry" / f"v{version}"
output.mkdir(parents=True, exist_ok=True)
for name in hashes:
    shutil.copyfile(package / name, output / name)
shutil.copyfile(notice, output / notice.name)
