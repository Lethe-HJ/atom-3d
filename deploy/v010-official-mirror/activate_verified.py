#!/usr/bin/env python3
"""One-time cache for the exact public v0.1.0 release, not a new release."""
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent
EXPECTED = {
    "schema": 1,
    "tag": "v0.1.0",
    "revision": "386aaeb6ea38f1f5d2ea6aa01c87d2112516c2e1",
    "sha256": "65e50858ea78a79c36f2d9a263d9ac1549028262d2fc1881a76d6efde8b57277",
}
RELEASE_ID = 487447025

def main():
    state_arg = sys.argv.index("--state") + 1
    state = Path(sys.argv[state_arg]).resolve()
    sys.path.insert(0, str(state))
    import pull_release as deploy

    archive = ROOT / deploy.ASSET
    if archive.stat().st_size != 448905:
        raise SystemExit("Unexpected mirror size")
    payload = archive.read_bytes()
    manifest = (ROOT / deploy.MANIFEST).read_bytes()
    if json.loads(manifest) != EXPECTED or hashlib.sha256(payload).hexdigest() != EXPECTED["sha256"]:
        raise SystemExit("Mirror differs from the verified GitHub Release")

    actual_get = deploy.get
    actual_latest = deploy.latest_release
    root_url = f"https://github.com/{deploy.REPO}/releases/download/{EXPECTED['tag']}/"
    cache = {root_url + deploy.ASSET: payload, root_url + deploy.MANIFEST: manifest}

    def cached_get(url, cap):
        if url not in cache:
            return actual_get(url, cap)
        data = cache[url]
        if len(data) > cap:
            raise ValueError("Mirrored release asset exceeds normal cap")
        return data

    def check_latest():
        chosen = actual_latest()
        if chosen is None or chosen[1] != RELEASE_ID or chosen[2]["tag_name"] != EXPECTED["tag"]:
            raise SystemExit("The mirrored release is not the current eligible release")
        return chosen

    deploy.get = cached_get
    deploy.latest_release = check_latest
    deploy.main()

if __name__ == "__main__":
    main()
