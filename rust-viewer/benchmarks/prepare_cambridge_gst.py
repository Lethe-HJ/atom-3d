"""Extract the unmodified Glass 7K file and a separately named legacy-prefix derivative."""
from pathlib import Path
from zipfile import ZipFile
import argparse
import hashlib

ARCHIVE_SHA = "43e8a90d6aedef40bd269bb0effd097f802628bed5b2bce8d692b3d66595766b"
MEMBER_SHA = "f278b3751fbf683cd2ec6cb3c2518eca86ca7c7ff6dc87738793d87f98b1e2a3"
MEMBER = "glassGAP7K.xyz"
PREFIX = b"Atoms. "

p = argparse.ArgumentParser()
p.add_argument("archive", type=Path)
p.add_argument("output", type=Path)
a = p.parse_args()
a.output.mkdir(exist_ok=True, parents=True)
with a.archive.open("rb") as f:
    assert hashlib.file_digest(f, "sha256").hexdigest() == ARCHIVE_SHA
files = [a.output / n for n in ("glassGAP7K-original.extxyz", "glassGAP7K-no-quippy-prefix.extxyz")]
with (ZipFile(a.archive) as z, z.open(MEMBER) as source,
      files[0].open("xb") as original, files[1].open("xb") as derived):
    for index in range(201):
        count, header = source.readline(), source.readline()
        assert int(count) == 7200
        assert header.startswith(PREFIX) and b" Properties=species:S:1:pos:R:3:Z:I:1" in header
        original.write(count + header)
        derived.write(count + header[len(PREFIX):])
        for _ in range(7200):
            row = source.readline()
            assert len(row.split()) == 5
            original.write(row)
            derived.write(row)
    assert source.read(1) == b""
for path in files:
    with path.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    if path == files[0]:
        assert digest == MEMBER_SHA
    print(f"{digest} {path.stat().st_size:>10} {path}")
