"""Copy project and Cargo dependency notices into the static output."""
import json
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "dist"
shutil.copyfile(ROOT.parent / "LICENSE", DEST / "LICENSE.txt")
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1",
     "--filter-platform", "wasm32-unknown-unknown"], cwd=ROOT,
))
seen = set()
with (DEST / "THIRD-PARTY-NOTICES.txt").open("w", encoding="utf8") as out:
    for item in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        if not item["source"]:
            continue
        directory = Path(item["manifest_path"]).parent
        out.write(f"\n=== {item['name']} {item['version']} ({item['license'] or 'see license file'}) ===\n")
        for path in sorted(directory.glob("*")):
            if (path.is_file() and not path.is_symlink() and
                    path.name.upper().startswith(("LICENSE", "NOTICE", "COPYING"))):
                body = path.read_text(encoding="utf8", errors="replace")
                if body in seen:
                    out.write(f"\n-- {path.name}: already reproduced above --\n")
                else:
                    seen.add(body)
                    out.write(f"\n-- {path.name} --\n{body}\n")
