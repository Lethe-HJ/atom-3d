import hashlib
import tempfile
import unittest
from pathlib import Path

from generate_xyz import FIXTURE, generate


class GenerateTests(unittest.TestCase):
    def test_finite_single_frame_and_deterministic(self):
        with tempfile.TemporaryDirectory() as tmp:
            a, b = (Path(tmp) / n for n in ("a.xyz", "b.xyz"))
            count, size, digest = generate(a, 19_733, 7)
            self.assertEqual((count, size, digest), generate(b, count, 7))
            data = a.read_bytes()
            self.assertEqual(data, b.read_bytes())
            self.assertEqual(hashlib.sha256(data).hexdigest(), digest)
            lines = data.splitlines()
            self.assertEqual(lines[0], b"19733")
            self.assertEqual(len(lines), count + 2)
            for row in lines[2:]:
                element, x, y, z = row.split()
                self.assertIn(element, {b"Au", b"Ag", b"Cu", b"Ni", b"Pt", b"Pd"})
                self.assertTrue(all(-512 <= float(p) < 512 for p in (x, y, z)))

    def test_fixture_control_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "regression.xyz"
            self.assertEqual(generate(path, 9, 1, fixture=True)[0], 6)
            data = path.read_bytes()
            self.assertEqual(data, FIXTURE)
            self.assertEqual(data.count(b"\r\n"), 7)
            self.assertFalse(data.endswith(b"\n"))
            self.assertTrue(data.endswith(b"Au 1000.25 -900.125 50"))

    def test_atomic_no_clobber_and_replace(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "output.xyz"
            path.write_bytes(b"do not clobber")
            with self.assertRaises(FileExistsError):
                generate(path, 1, 0)
            self.assertEqual(path.read_bytes(), b"do not clobber")
            generate(path, 1, 0, replace=True)
            self.assertEqual(len(path.read_bytes().splitlines()), 3)
            self.assertEqual(list(Path(tmp).iterdir()), [path])


if __name__ == "__main__":
    unittest.main()
