"""Independent libAtoms check of a coordinate-only browser round trip.

Run with extxyz==0.4.8 and NumPy. Use --write-fixture /tmp/alloy.extxyz, edit
row 2 to (1.125, 2.25, 3.375), then pass the actual browser download here.
The Python regex reader preserves 64-bit IDs; the C backend narrows them.
Use the C backend only for logical columns because the Python backend
misreads short T/F row tokens in 0.4.8. Neither file is modified.
"""
import argparse
import io
from pathlib import Path

FIXTURE = """3
Lattice="4 0 0 1.25 5 0 -0.5 0.75 6" Properties=species:S:1:pos:R:3:id:I:1:oxidation_state:I:1:label:S:1:active:L:1 pbc="T F T" title="alloy control"
Fe 0.0625 0.125 0.25 9007199254740992 2 alpha T
Ni 1.25 2.5 3.75 9007199254740993 3 beta F
Co -0.5 0.75 1.0 -9007199254740993 2 gamma T
"""


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("edited", type=Path, nargs="?")
    cli.add_argument("--original", type=Path)
    cli.add_argument("--write-fixture", type=Path)
    args = cli.parse_args()
    if args.write_fixture:
        with args.write_fixture.open("x", encoding="utf-8", newline="\n") as f:
            f.write(FIXTURE)
    if not args.edited:
        if not args.write_fixture:
            cli.error("provide an edited export or --write-fixture")
        return
    try:
        import numpy as np
        from extxyz import read_dicts
    except ImportError as exc:
        cli.exit(2, f"Requires libAtoms extxyz and NumPy: {exc}\n")
    from importlib.metadata import version
    print(f"libAtoms extxyz {version('extxyz')} (pure Python), NumPy {np.__version__}")
    original = read_dicts(args.original or io.StringIO(FIXTURE), use_cextxyz=False, use_regex=True)
    edited = read_dicts(args.edited, use_cextxyz=False, use_regex=True)
    if args.original is not None:
        for path in (args.original, args.edited):
            np.testing.assert_array_equal(read_dicts(path).arrays["active"], [True, False, True])
    else:
        np.testing.assert_array_equal(read_dicts(args.edited).arrays["active"], [True, False, True])
    for image in (original, edited):
        assert image.natoms == 3
        assert set(image.arrays) == {"species", "pos", "id", "oxidation_state", "label", "active"}
        assert set(image.info) == {"title"}
        # libAtoms Frame.cell convention: vectors are columns.
        np.testing.assert_array_equal(image.cell, [[4, 1.25, -0.5], [0, 5, 0.75], [0, 0, 6]])
        np.testing.assert_array_equal(image.pbc, [True, False, True])
        assert image.info["title"] == "alloy control"
        np.testing.assert_array_equal(image.arrays["species"], ["Fe", "Ni", "Co"])
        ids = image.arrays["id"]
        assert ids.dtype.kind == "i" and ids.dtype.itemsize >= 8, ids.dtype
        np.testing.assert_array_equal(ids, np.array(
            [9007199254740992, 9007199254740993, -9007199254740993], dtype=np.int64
        ))
        np.testing.assert_array_equal(image.arrays["oxidation_state"], [2, 3, 2])
        np.testing.assert_array_equal(image.arrays["label"], ["alpha", "beta", "gamma"])
        assert image.arrays["active"].dtype.kind == "b"
    positions = [[0.0625, 0.125, 0.25], [1.25, 2.5, 3.75], [-0.5, 0.75, 1.0]]
    np.testing.assert_array_equal(original.arrays["pos"], positions)
    positions[1] = [1.125, 2.25, 3.375]
    np.testing.assert_array_equal(edited.arrays["pos"], positions)
    print("PASS: only row 2 coordinates changed")


if __name__ == "__main__":
    main()
