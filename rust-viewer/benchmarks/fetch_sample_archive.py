"""Download a pinned publisher archive with validated, resumable byte ranges."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from hashlib import file_digest
from pathlib import Path
import shutil
import subprocess
import time

ARCHIVES={
    "au": ("https://tore.tuhh.de/dspace-cris-server/api/core/bitstreams/1143bccd-1f29-447d-ae5f-6b52e1fbac08/content",45079598,"d94a959533972ff48f9be4654e23104e0cf5329b3889580628cb015d4d402305"),
    "cambridge": ("https://api.repository.cam.ac.uk/server/api/core/bitstreams/41e233e0-5329-48bd-bc64-b832cdc5541c/content",71027332,"43e8a90d6aedef40bd269bb0effd097f802628bed5b2bce8d692b3d66595766b"),
}
p=argparse.ArgumentParser()
p.add_argument("archive", choices=ARCHIVES)
p.add_argument("output",type=Path)
p.add_argument("--workers", type=int, default=6, choices=range(1,9))
a=p.parse_args()
url, size, sha=ARCHIVES[a.archive]
chunk=1024*1024
folder=a.output.with_suffix(".parts")
folder.mkdir(parents=True,exist_ok=True)

def retrieve(start):
    end=min(size-1,start+chunk-1)
    wanted=end-start+1
    ready=folder/f"{start:012d}.part"
    if ready.exists() and ready.stat().st_size==wanted:
        return ready
    fragment=ready.with_suffix(".tmp")
    header=ready.with_suffix(".headers")
    for attempt in range(5):
        already=fragment.stat().st_size if fragment.exists() else 0
        if already>=wanted:
            already=0
        begin=start+already
        args=["curl","-4","-fsSL","--connect-timeout","10","--max-time","160","--max-filesize",str(wanted),
            "--range",f"{begin}-{end}","--dump-header",str(header),url]
        with fragment.open("ab" if already else "wb") as f:
            status=subprocess.run(args, stdout=f,check=False).returncode
        expected=f"content-range: bytes {begin}-{end}/{size}"
        matched=header.exists() and expected in header.read_text(encoding="latin1").lower().splitlines()
        if not matched:
            fragment.unlink(missing_ok=True)
        elif fragment.stat().st_size==wanted and status==0:
            fragment.replace(ready)
            header.unlink(missing_ok=True)
            return ready
        elif fragment.stat().st_size>=wanted:
            fragment.unlink(missing_ok=True)
        time.sleep(attempt+1)
    raise RuntimeError(f"could not retrieve the exact publisher range {start}-{end}")

with ThreadPoolExecutor(max_workers=a.workers) as pool:
    pieces=[]
    for i,part in enumerate(pool.map(retrieve,range(0,size,chunk)),1):
        pieces.append(part)
        if i%8==0: print(f"{a.archive}: {i} verified ranges",flush=True)
temp=a.output.with_suffix(".complete")
with temp.open("wb") as out:
    for part in pieces:
        with part.open("rb") as f: shutil.copyfileobj(f,out)
with temp.open("rb") as f:
    actual=file_digest(f,"sha256").hexdigest()
if temp.stat().st_size!=size or actual!=sha:
    raise RuntimeError(f"{a.archive}: publisher checksum mismatch: {actual}")
temp.replace(a.output)
print(f"{sha} {size} {a.output}",flush=True)
