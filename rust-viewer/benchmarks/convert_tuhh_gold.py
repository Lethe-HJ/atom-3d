#!/usr/bin/env python3
"""Convert one pinned TORE CC0 coarsened nanoporous-Au dump to plain XYZ."""
import argparse
import hashlib
import math
import os
from pathlib import Path
import tempfile
import zipfile

MEMBER = "200_35_449_120_0900.0504.txt"
SOURCE_URL = "https://tore.tuhh.de/dspace-cris-server/api/core/bitstreams/1143bccd-1f29-447d-ae5f-6b52e1fbac08/content"
SOURCE_DOI = "10.15480/336.2393"
SOURCE_MD5 = "3fdc3424637384b52ddc2242b5c00b34"
SOURCE_SIZE = 45_079_598
ATOM_COUNT = 11_222_395


def check_archive(path):
    if path.stat().st_size != SOURCE_SIZE:
        raise ValueError("publisher archive size differs")
    with path.open("rb") as src:
        if hashlib.file_digest(src, "md5").hexdigest() != SOURCE_MD5:
            raise ValueError("publisher archive checksum differs")


def rows(source, output):
    def require(expected):
        if source.readline().strip() != expected:
            raise ValueError(f"missing dump header {expected!r}")

    require(b"ITEM: TIMESTEP")
    timestep = [int(x) for x in source.readline().split()]
    if timestep != [504, 200008]:
        raise ValueError("unexpected snapshot timestep")
    require(b"ITEM: NUMBER OF ATOMS")
    if int(source.readline()) != ATOM_COUNT:
        raise ValueError("unexpected snapshot atom count")
    if not source.readline().startswith(b"ITEM: BOX BOUNDS"):
        raise ValueError("missing original box")
    box = [tuple(float(x) for x in source.readline().split()) for _ in range(3)]
    if box != [(0.0, 816.0)] * 3:
        raise ValueError(f"unexpected orthogonal box: {box!r}")
    require(b"ITEM: ATOMS id type x y z")
    output.write(f"{ATOM_COUNT}\nTU Hamburg nanoporous Au; DOI {SOURCE_DOI}; timestep 504; Angstrom\n".encode())
    for row in range(ATOM_COUNT):
        parts = source.readline().split()
        if len(parts) != 5 or parts[1] != b"2" or int(parts[0]) < 0:
            raise ValueError(f"expected occupied Au record at row {row + 1}")
        coords = parts[2:]
        if not all(math.isfinite(float(x)) for x in coords):
            raise ValueError(f"nonfinite coordinate at row {row + 1}")
        output.write(b"Au " + b" ".join(coords) + b"\n")
    # Reading the final member bytes also checks ZIP CRC; no second frame is accepted.
    if any(line.strip() for line in source):
        raise ValueError("extra records after the single snapshot")
    return box


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("archive", type=Path, help=f"ZIP downloaded intact from {SOURCE_URL}")
    p.add_argument("xyz", type=Path, help="new output file; never overwrites an existing path")
    args = p.parse_args()
    check_archive(args.archive)
    if args.xyz.exists():
        raise FileExistsError(args.xyz)
    with zipfile.ZipFile(args.archive) as archive:
        if archive.namelist() != [MEMBER]:
            raise ValueError("unexpected ZIP member list")
        fd, tmp = tempfile.mkstemp(prefix=".gold-", dir=args.xyz.parent)
        try:
            with os.fdopen(fd, "wb", buffering=1024 * 1024) as target, archive.open(MEMBER) as source:
                box = rows(source, target)
            os.link(tmp, args.xyz)  # Atomic no-clobber publish of fully validated file.
        finally:
            os.unlink(tmp)
    print(f"{args.xyz}: {ATOM_COUNT:,} occupied Au rows; original box {box}; DOI {SOURCE_DOI}")
    print("Plain XYZ preserves coordinate text; original site IDs and box are in source ZIP only.")


if __name__ == "__main__":
    main()
