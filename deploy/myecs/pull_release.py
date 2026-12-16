#!/usr/bin/env python3
"""Install a validated static atom-3d GitHub Release without a server credential."""
import argparse
import fcntl
import hashlib
import html
import io
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

REPO = "Lethe-HJ/atom-3d"
ASSET = "atom-3d-site.zip"
MANIFEST = "atom-3d-manifest.json"
MAX_BYTES = 64 * 1024 * 1024
REQUIRED = {"index.html", "viewer.css", "xyz-worker.js", "pkg/atom3d.js", "pkg/atom3d_bg.wasm"}
IP = "81.71.84.163"


def get(url, cap):
    request = urllib.request.Request(url, headers={"User-Agent": "atom-3d-myecs-release/1"})
    with urllib.request.urlopen(request, timeout=25) as response:
        data = response.read(cap + 1)
    if len(data) > cap:
        raise ValueError("GitHub response over size limit")
    return data


def latest_release():
    url = f"https://api.github.com/repos/{REPO}/releases?per_page=20"
    candidates = []
    for release in json.loads(get(url, 2 * 1024 * 1024)):
        if release["draft"] or not release.get("published_at"):
            continue
        assets = {x["name"]: x for x in release.get("assets", []) if x["state"] == "uploaded"}
        if ASSET in assets and MANIFEST in assets:
            candidates.append((release["published_at"], release["id"], release, assets))
    return max(candidates, key=lambda x: (x[0], x[1])) if candidates else None


def allowed_asset(asset):
    url = asset["browser_download_url"]
    if not url.startswith(f"https://github.com/{REPO}/releases/download/"):
        raise ValueError("unexpected release asset URL")
    return url


def extract_verified(data, dest):
    with zipfile.ZipFile(io.BytesIO(data)) as src:
        entries = src.infolist()
        if len(entries) > 2048 or sum(x.file_size for x in entries) > MAX_BYTES:
            raise ValueError("archive over expansion limit")
        seen = set()
        for entry in entries:
            bits = entry.filename.split("/")
            p = PurePosixPath(entry.filename)
            kind = stat.S_IFMT((entry.external_attr >> 16) & 0xFFFF)
            if (entry.is_dir() or p.is_absolute() or entry.filename in seen
                    or kind not in (0, stat.S_IFREG)
                    or any(not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*", x) for x in bits)):
                raise ValueError("unsafe ZIP member")
            seen.add(entry.filename)
            t = dest.joinpath(*bits)
            t.parent.mkdir(parents=True, exist_ok=True)
            with src.open(entry) as read, t.open("xb") as write:
                shutil.copyfileobj(read, write)
            t.chmod(0o644)
        if not REQUIRED.issubset(seen):
            raise ValueError("missing browser files")
    with (dest / "pkg/atom3d_bg.wasm").open("rb") as f:
        if f.read(4) != b"\0asm":
            raise ValueError("invalid WASM header")
    for directory, *_ in os.walk(dest):
        Path(directory).chmod(0o755)


def atomic_text(path, value, mode=0o644):
    fd, tmp = tempfile.mkstemp(prefix=".pending-", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as stream:
            stream.write(value)
            stream.flush()
            os.fsync(stream.fileno())
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


def healthy(version):
    for route, mime in [("", "text/html"), ("xyz-worker.js", "application/javascript"),
                        ("pkg/atom3d_bg.wasm", "application/wasm")]:
        url = f"https://{IP}/atom-3d/versions/{version}/{route}"
        result = subprocess.run(
            ["/usr/bin/curl", "--noproxy", "*", "--fail", "--silent", "--show-error",
             "--connect-timeout", "4", "--max-time", "10", "--head", "--output", "/dev/null",
             "--write-out", "%{content_type}", "--resolve", f"{IP}:443:127.0.0.1", url],
            check=True, capture_output=True, text=True).stdout
        if result.split(";", 1)[0] != mime:
            raise ValueError(f"unexpected MIME for {route or 'index'}: {result}")


def install(site, state, check):
    chosen = latest_release()
    if chosen is None:
        print("No deployable GitHub Release yet; keeping current preview.")
        return
    timestamp, rid, release, assets = chosen
    previous = state / "release.json"
    if previous.exists():
        old = json.loads(previous.read_text())
        if (timestamp, rid) <= (old["published_at"], old["release_id"]):
            print("Latest GitHub Release is already deployed.")
            return
    print(f"Candidate release {rid} / {release['tag_name']!r}")
    if check:
        return
    manifest = json.loads(get(allowed_asset(assets[MANIFEST]), 16 * 1024))
    revision = manifest.get("revision", "")
    digest = manifest.get("sha256", "")
    if (manifest.get("schema") != 1 or manifest.get("tag") != release["tag_name"]
            or not re.fullmatch(r"[0-9a-f]{40}", revision)
            or not re.fullmatch(r"[0-9a-f]{64}", digest)):
        raise ValueError("bad release manifest")
    archive = get(allowed_asset(assets[ASSET]), MAX_BYTES)
    if hashlib.sha256(archive).hexdigest() != digest:
        raise ValueError("archive SHA-256 mismatch")
    version = f"{rid}-{revision[:12]}-{digest[:12]}"
    versions = site / "versions"
    versions.mkdir(mode=0o755, exist_ok=True)
    target = versions / version
    if not target.exists():
        with tempfile.TemporaryDirectory(prefix=".stage-", dir=versions) as tmp:
            path = Path(tmp) / "unpacked"
            path.mkdir()
            extract_verified(archive, path)
            os.rename(path, target)
    healthy(version)
    backup = state / "previous-index.html"
    atomic_text(backup, (site / "index.html").read_text(), mode=0o600)
    href = html.escape(f"./versions/{version}/", quote=True)
    atomic_text(site / "index.html", (
        '<!doctype html><html lang="zh-CN"><meta charset="utf-8">'
        f'<title>atom-3d</title><meta http-equiv="refresh" content="0;url={href}">'
        f'<a href="{href}">打开 atom-3d</a></html>\n'))
    atomic_text(previous, json.dumps({"release_id": rid, "published_at": timestamp,
                                     "version": version, "revision": revision}) + "\n", mode=0o600)
    print(f"Activated {release['tag_name']!r} at version {version}.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, type=Path)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--check", action="store_true", help="query GitHub without changing the site")
    args = parser.parse_args()
    if not (args.site / "index.html").is_file():
        raise SystemExit("Installed preview index is missing")
    args.state.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (args.state / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        install(args.site, args.state, args.check)


if __name__ == "__main__":
    main()
