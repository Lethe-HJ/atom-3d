#!/usr/bin/env python3
"""Install a validated static atom-3d GitHub Release without a server credential."""
import argparse
import fcntl
import hashlib
import ctypes
import ipaddress
import io
import json
import os
import re
import shutil
import stat
import subprocess
import tempfile
import zipfile
from pathlib import Path, PurePosixPath

REPO = "Lethe-HJ/atom-3d"
ASSET = "atom-3d-site.zip"
MANIFEST = "atom-3d-manifest.json"
MAX_BYTES = 64 * 1024 * 1024
ROUTES = {
    "": ("index.html", "text/html"),
    "viewer.css": ("viewer.css", "text/css"),
    "xyz-worker.js": ("xyz-worker.js", "application/javascript"),
    "trajectory-worker.js": ("trajectory-worker.js", "application/javascript"),
    "density-worker.js": ("density-worker.js", "application/javascript"),
    "sample-fetch.js": ("sample-fetch.js", "application/javascript"),
    "snapshot-cache.js": ("snapshot-cache.js", "application/javascript"),
    "pkg/atom3d.js": ("pkg/atom3d.js", "application/javascript"),
    "pkg/atom3d_bg.wasm": ("pkg/atom3d_bg.wasm", "application/wasm"),
}
REQUIRED = {filename for filename, _ in ROUTES.values()}
STAGE_PREFIX = ".atom-3d-stage-"
LAYOUT = "single-live-v1"


def get(url, cap):
    # github.com redirects release files to its asset CDN. On this server
    # the CDN can deliver slowly or stall on the first request. Bound both
    # size and total subprocess time while allowing a fresh IPv4 retry.
    with tempfile.TemporaryDirectory(prefix="atom3d-download-") as temp:
        path = Path(temp) / "response"
        result = subprocess.run(
            ["/usr/bin/curl", "--ipv4", "--proto", "=https", "--proto-redir", "=https",
             "--location", "--max-redirs", "5", "--fail", "--silent", "--show-error",
             "--connect-timeout", "8", "--max-time", "90", "--retry", "1", "--retry-all-errors",
             "--retry-max-time", "120", "--max-filesize", str(cap), "--user-agent",
             "atom-3d-myecs-release/2", "--output", str(path), url],
            capture_output=True, timeout=165,
        )
        if result.returncode != 0:
            raise ValueError(f"GitHub download failed (curl {result.returncode})")
        with path.open("rb") as response:
            data = response.read(cap + 1)
        if len(data) > cap:
            raise ValueError("GitHub response over size limit")
        return data


def latest_release():
    url = f"https://api.github.com/repos/{REPO}/releases?per_page=20"
    candidates = []
    for release in json.loads(get(url, 2 * 1024 * 1024)):
        if release["draft"] or release.get("prerelease") or not release.get("published_at"):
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
                    or kind not in (0, stat.S_IFREG) or bits[0] in {"versions", "sample-data"}
                    or any(not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*", x) for x in bits)):
                raise ValueError("unsafe ZIP member")
            seen.add(entry.filename)
            t = dest.joinpath(*bits)
            t.parent.mkdir(parents=True, exist_ok=True)
            with src.open(entry) as read, t.open("xb") as write:
                shutil.copyfileobj(read, write)
            t.chmod(0o644)
        if not REQUIRED.issubset(seen) or any(not (dest / name).stat().st_size for name in REQUIRED):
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


def healthy(site, public_ip):
    """Check that the stable HTTPS routes serve the exact active files, not stale assets."""
    for route, (filename, mime) in ROUTES.items():
        expected = (site / filename).read_bytes()
        url = f"https://{public_ip}/atom-3d/{route}"
        result = subprocess.run(
            ["/usr/bin/curl", "--noproxy", "*", "--fail", "--silent", "--show-error",
             "--connect-timeout", "4", "--max-time", "10", "--max-filesize",
             str(len(expected)), "--write-out", "\n%{content_type}",
             "--resolve", f"{public_ip}:443:127.0.0.1", url],
            check=True, capture_output=True,
        ).stdout
        body, _, content_type = result.rpartition(b"\n")
        if content_type.split(b";", 1)[0] != mime.encode() or body != expected:
            raise ValueError(f"incorrect HTTPS response at stable route {route or 'index'}")


def identity(path):
    st = path.stat(follow_symlinks=False)
    if not stat.S_ISDIR(st.st_mode):
        raise ValueError(f"Not a real directory: {path}")
    return [st.st_dev, st.st_ino]


def exchange(left, right):
    # www is the Docker bind mount. Exchange its child, never the mount itself.
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_uint]
    rename.restype = ctypes.c_int
    if rename(-100, os.fsencode(left), -100, os.fsencode(right), 2):  # RENAME_EXCHANGE
        errno = ctypes.get_errno()
        raise OSError(errno, os.strerror(errno))


def save_json(path, data):
    atomic_text(path, json.dumps(data) + "\n", mode=0o600)


def recover(site, state, public_ip):
    pending = state / "pending.json"
    if not pending.exists():
        return
    txn = json.loads(pending.read_text())
    if not re.fullmatch(r"\.atom-3d-stage-[a-z0-9_]{8}", txn["stage"]):
        raise ValueError("invalid staging directory in deploy journal")
    stage = site.parent.parent / txn["stage"]
    active = identity(site)
    if active == txn["new"]:
        if stage.exists() and identity(stage) != txn["old"]:
            raise ValueError("deployment journal no longer matches previous site")
        deployed = state / "release.json"
        committed = deployed.exists() and json.loads(deployed.read_text()) == txn["release"]
        if not committed:
            if not stage.is_dir():
                raise ValueError("previous site is missing; cannot safely complete deployment")
            try:
                healthy(site, public_ip)
                save_json(deployed, txn["release"])
            except Exception:
                exchange(site, stage)
                raise
        if stage.exists():
            shutil.rmtree(stage)
        (state / "previous-index.html").unlink(missing_ok=True)
    elif active == txn["old"]:
        if stage.exists():
            if identity(stage) != txn["new"]:
                raise ValueError("deployment journal no longer matches candidate site")
            shutil.rmtree(stage)
    else:
        raise ValueError("deployment journal no longer matches active site")
    pending.unlink()


def install(site, state, check, public_ip):
    if not check:
        recover(site, state, public_ip)
        # Clean only our pre-journal staging directories (for example an interrupted download).
        for orphan in site.parent.parent.iterdir():
            if re.fullmatch(r"\.atom-3d-stage-[a-z0-9_]{8}", orphan.name):
                identity(orphan)
                shutil.rmtree(orphan)
    chosen = latest_release()
    if chosen is None:
        print("No deployable GitHub Release yet; keeping current site.")
        return
    timestamp, rid, release, assets = chosen
    previous = state / "release.json"
    if previous.exists():
        old = json.loads(previous.read_text())
        order = (old["published_at"], old["release_id"])
        if (timestamp, rid) < order or ((timestamp, rid) == order and old.get("layout") == LAYOUT):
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
    # Stage outside /site (public Nginx root), but on the same filesystem.
    stage = Path(tempfile.mkdtemp(prefix=STAGE_PREFIX, dir=site.parent.parent))
    pending = state / "pending.json"
    try:
        extract_verified(archive, stage)
        samples = site / "sample-data"
        if samples.exists():
            identity(samples)
            # Preserve existing sample URLs and inodes without copying multi-GB data.
            shutil.copytree(samples, stage / "sample-data", symlinks=True, copy_function=os.link)
        save_json(pending, {
            "stage": stage.name, "old": identity(site), "new": identity(stage),
            "release": {"release_id": rid, "published_at": timestamp, "tag": release["tag_name"],
                        "revision": revision, "sha256": digest, "layout": LAYOUT},
        })
        exchange(site, stage)
        recover(site, state, public_ip)
    except Exception:
        # If exchange, validation or cleanup failed, use the on-disk journal to
        # decide whether the staging tree is the rejected candidate or still needed.
        if pending.exists() and identity(site) == json.loads(pending.read_text())["old"]:
            recover(site, state, public_ip)
        elif not pending.exists() and stage.exists():
            shutil.rmtree(stage)
        raise
    print(f"Activated {release['tag_name']!r} at /atom-3d/; removed previous versions.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--site", required=True, type=Path)
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--public-ip", required=True, type=ipaddress.IPv4Address)
    parser.add_argument("--check", action="store_true", help="query GitHub without changing the site")
    args = parser.parse_args()
    if args.site.name != "atom-3d" or not args.site.is_absolute():
        raise SystemExit("--site must be an absolute path ending in /atom-3d")
    identity(args.site)
    if not (args.site / "index.html").is_file():
        raise SystemExit("Installed preview index is missing")
    args.state.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (args.state / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        install(args.site, args.state, args.check, str(args.public_ip))


if __name__ == "__main__":
    main()
