"""Generate the critical HTML and deterministic gzip companions for Nginx."""
import gzip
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

boot = (dist / "pkg/atom3d.js").read_text(encoding="utf-8")
for symbol in ("StreamingXyz", "TrajectoryIndexer", "PeriodicCrystal", "ExplicitMolecule",
               "BondSnapshot", "DensityVolume"):
    if re.search(rf"^export class {symbol}\b", boot, re.M):
        raise SystemExit(f"{symbol} leaked into the viewer entry bundle")

assets = [index, dist / "viewer.css", dist / "samples/catalog.json", *dist.glob("*.js"),
          *dist.glob("pkg/*.js"), *dist.glob("pkg/*.wasm")]
for path in assets:
    raw = path.read_bytes()
    compressed = gzip.compress(raw, compresslevel=9, mtime=0)
    companion = path.with_name(path.name + ".gz")
    if len(compressed) < len(raw):
        companion.write_bytes(compressed)
    else:
        companion.unlink(missing_ok=True)
