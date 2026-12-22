"""Generate the critical HTML and deterministic gzip companions for Nginx."""
import gzip
import hashlib
import re
import sys
from pathlib import Path

dist = Path(sys.argv[1])
index = dist / "index.html"
style = (dist / "viewer.css").read_text(encoding="utf-8")
html = index.read_text(encoding="utf-8")
stylesheet = '<link rel="stylesheet" href="./viewer.css">'
if html.count(stylesheet) != 1 or re.search(r"</style", style, re.IGNORECASE):
    raise SystemExit("Missing stylesheet slot or unsafe inline CSS")
index.write_text(html.replace(stylesheet, f"<style>\n{style}</style>"), encoding="utf-8")

# Same release URL can serve new bundled file bytes. A hit needs no HTTP
# revalidation, so salt bundled cache keys with a build-time sample digest.
digest = hashlib.sha256()
for sample in sorted((dist / "samples").iterdir()):
    if sample.suffix not in {".json", ".xyz", ".extxyz", ".mol", ".sdf"}:
        continue
    digest.update(sample.name.encode("utf-8") + b"\0")
    digest.update(hashlib.sha256(sample.read_bytes()).digest())
helper = dist / "sample-fetch.js"
sample_code = helper.read_text(encoding="utf-8")
marker = "__ATOM3D_SAMPLE_SET__"
if sample_code.count(marker) != 1:
    raise SystemExit("Missing unique sample cache build marker")
helper.write_text(sample_code.replace(marker, digest.hexdigest()), encoding="utf-8")

boot = (dist / "pkg/atom3d.js").read_text(encoding="utf-8")
for symbol in ("StreamingXyz", "TrajectoryIndexer", "PeriodicCrystal", "ExplicitMolecule",
               "BondSnapshot", "DensityVolume"):
    if re.search(rf"^export class {symbol}\b", boot, re.M):
        raise SystemExit(f"{symbol} leaked into the viewer entry bundle")
if re.search(r"^export function encode_png\b", boot, re.M):
    raise SystemExit("PNG encoder leaked into the viewer entry bundle")

assets = [index, dist / "viewer.css", dist / "samples/catalog.json", *dist.glob("*.js"),
          *dist.glob("pkg/*.js"), *dist.glob("pkg/*.wasm"),
          *dist.glob("symmetry/*/*.js"), *dist.glob("symmetry/*/*.wasm")]
for path in assets:
    raw = path.read_bytes()
    compressed = gzip.compress(raw, compresslevel=9, mtime=0)
    companion = path.with_name(path.name + ".gz")
    if len(compressed) < len(raw):
        companion.write_bytes(compressed)
    else:
        companion.unlink(missing_ok=True)
