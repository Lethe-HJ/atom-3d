"""Independent reader acceptance for actual native or browser interface exports.

Use ase==3.26.0 in an isolated environment. Native fixture:
  ATOM3D_INTERFACE_ASE_FIXTURE=/tmp/native.extxyz cargo test --locked exact_original_ids_extxyz_interop_fixture
Browser download fixture:
  ATOM3D_INTERFACE_UI=1 ATOM3D_INTERFACE_ASE_OUTPUT=/tmp/browser.extxyz node benchmarks/smoke_chrome.mjs "$CHROME"
Then run this script with --fixture native or browser. Files are never changed.
"""
import argparse
from pathlib import Path
import shlex

import ase
import numpy as np
from ase.io import read


def check(path: Path, fixture: str) -> None:
    assert ase.__version__ == "3.26.0", f"Expected ASE 3.26.0; got {ase.__version__}"
    text = path.read_text(encoding="utf-8")
    lines = text.splitlines()
    count = int(lines[0])
    header = dict(token.split("=", 1) for token in shlex.split(lines[1]))
    props = header["Properties"].split(":")
    assert "source_id_decimal:S:1" in header["Properties"]
    assert "source_id:I:1" not in header["Properties"]
    offsets = {}
    cursor = 0
    for name, kind, width in zip(props[::3], props[1::3], props[2::3]):
        offsets[name] = cursor
        cursor += int(width)
    rows = [line.split() for line in lines[2:]]
    assert len(rows) == count
    assert all(len(row) == cursor for row in rows)
    atoms = read(path, format="extxyz")
    assert len(atoms) == count == (5 if fixture == "native" else 12)
    np.testing.assert_array_equal(atoms.pbc, [True, True, False])
    np.testing.assert_array_equal(atoms.cell.array, np.array(header["Lattice"].split(), dtype=float).reshape((3, 3)))
    p = offsets["pos"]
    np.testing.assert_array_equal(atoms.positions, [[float(v) for v in row[p:p+3]] for row in rows])
    assert atoms.get_chemical_symbols() == [row[offsets["species"]] for row in rows]
    np.testing.assert_array_equal(atoms.arrays["id"], np.arange(1, count + 1))
    expected = {
        ("substrate", 0): "2147483648",
        ("substrate", 1): "9007199254740993",
    }
    if fixture == "native":
        expected.update({("substrate", 2): "-9223372036854775808", ("substrate", 3): "17"})
    seen = set()
    for i, row in enumerate(rows):
        side = str(atoms.arrays["source_side"][i])
        source_row = int(atoms.arrays["source_row"][i])
        key = (side, source_row)
        seen.add(key)
        assert bool(atoms.arrays["source_has_id"][i]) == (key in expected)
        actual = atoms.arrays["source_id_decimal"][i]
        assert isinstance(actual, str)
        assert actual == expected.get(key, "0") == row[offsets["source_id_decimal"]]
    assert expected.keys() <= seen
    assert ("film", 0) in seen
    assert "source_id" not in atoms.arrays
    z = atoms.positions[:, 2]
    sides = atoms.arrays["source_side"]
    assert abs(float(z[sides == "film"].min() - z[sides == "substrate"].max()) - 2.5) < 1e-12
    assert abs(float(atoms.cell[2, 2]) - 15.5) < 1e-12
    area = np.linalg.norm(np.cross(atoms.cell[0], atoms.cell[1]))
    assert abs(float(area) - (4 if fixture == "native" else 3)) < 1e-12
    print(f"ASE {ase.__version__}, NumPy {np.__version__}: {fixture}, {count} rows, exact decimal IDs, presence flags, positions, cell and PBC.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    parser.add_argument("--fixture", choices=("native", "browser"), required=True)
    args = parser.parse_args()
    check(args.file, args.fixture)
