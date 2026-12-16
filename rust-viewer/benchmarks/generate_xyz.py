#!/usr/bin/env python3
"""Generate deterministic, single-frame XYZ benchmarks without extra dependencies."""

import argparse
import hashlib
import os
import tempfile
from pathlib import Path

DEFAULT_COUNT = 10_000_000
MAX_COUNT = 20_000_000
MASK64 = (1 << 64) - 1
MASK20 = (1 << 20) - 1
BATCH_SIZE = 8192
ELEMENTS = ("Au", "Au", "Au", "Ag", "Cu", "Ni", "Pt", "Pd")
FIXTURE = (
    b"6\r\nlate outlier and depth overlap; synthetic Angstrom coordinates\r\n"
    b"O 0 0 0.75\r\nH 0 0 -0.75\r\n"
    b"C -2.125 0.5 0\r\nN 1.75 -0.625 0\r\n"
    b"O 0.125 2.25 0\r\nAu 1000.25 -900.125 50"
)


def xyz_rows(count, seed):
    """Generate precise three-decimal coordinates with SplitMix64 and integer scaling."""
    for index in range(count):
        key = (seed + (index + 1) * 0x9E3779B97F4A7C15) & MASK64
        key = ((key ^ (key >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
        key = ((key ^ (key >> 27)) * 0x94D049BB133111EB) & MASK64
        key ^= key >> 31
        # Five dense clusters plus a sparse background, deliberately mixed in file
        # order so the first load blocks are useful without sorting the entire file.
        band = index & 7
        if band < 5:
            span = 48_000
            cx = (band - 2) * 96_000
            cy = ((band % 3) - 1) * 96_000
            cz = (band & 1) * 96_000 - 48_000
        else:
            span = 1_024_000
            cx = cy = cz = 0
        x = ((key & MASK20) * span >> 20) - span // 2 + cx
        y = (((key >> 20) & MASK20) * span >> 20) - span // 2 + cy
        z = (((key >> 40) & MASK20) * span >> 20) - span // 2 + cz
        # Division is only for the last display step. The decimal text rounds to
        # the exact millangstrom values above, even if the float is approximate.
        yield f"{ELEMENTS[key >> 60 & 7]} {x / 1000:.3f} {y / 1000:.3f} {z / 1000:.3f}\n"


def generate(path, count, seed, fixture=False, replace=False):
    """Write in bounded batches; publish a finished file atomically."""
    path = Path(path).expanduser()
    if not replace and path.exists():
        raise FileExistsError(f"{path} exists (use --force to replace)")
    digest = hashlib.sha256()
    size = 0
    with tempfile.NamedTemporaryFile(prefix=".xyz-", dir=path.parent, delete=False) as file:
        temp = Path(file.name)
        try:
            def write(data):
                nonlocal size
                file.write(data)
                digest.update(data)
                size += len(data)

            if fixture:
                write(FIXTURE)
                count = 6
            else:
                write(f"{count}\natom-3d M0 synthetic; splitmix64 seed={seed}; coordinates in Angstrom\n".encode("ascii"))
                batch = []
                for row in xyz_rows(count, seed):
                    batch.append(row)
                    if len(batch) == BATCH_SIZE:
                        write("".join(batch).encode("ascii"))
                        batch.clear()
                if batch:
                    write("".join(batch).encode("ascii"))
            file.close()
            if replace:
                temp.replace(path)
            else:
                os.link(temp, path)  # refuse to clobber even if another writer won
        finally:
            temp.unlink(missing_ok=True)
    return count, size, digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--count", type=int, default=DEFAULT_COUNT)
    parser.add_argument("--seed", type=lambda s: int(s, 0), default=0xA703D)
    parser.add_argument("--fixture", action="store_true", help="write the six-row late-outlier regression")
    parser.add_argument("--force", action="store_true", help="replace an existing destination atomically")
    args = parser.parse_args()
    if not 1 <= args.count <= MAX_COUNT:
        parser.error(f"--count must be 1 to {MAX_COUNT:,}")
    if not 0 <= args.seed <= MASK64:
        parser.error("--seed must fit in an unsigned 64-bit integer")
    try:
        count, size, digest = generate(args.output, args.count, args.seed, args.fixture, args.force)
    except OSError as error:
        parser.exit(1, f"{error}\n")
    print(f"{args.output}: {count:,} atoms, {size:,} bytes, sha256={digest}")


if __name__ == "__main__":
    main()
