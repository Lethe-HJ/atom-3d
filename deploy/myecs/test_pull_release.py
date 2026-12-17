import hashlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock
from zipfile import ZipFile

import pull_release as deploy


class SingleLiveTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.site = self.root / "www" / "atom-3d"
        self.state = self.root / "state"
        self.site.mkdir(parents=True)
        self.state.mkdir()
        (self.site / "index.html").write_bytes(b"old index")
        (self.site / "stale.js").write_bytes(b"old js")
        (self.site / "versions" / "old").mkdir(parents=True)
        (self.site / "versions" / "old" / "index.html").write_bytes(b"old preview")
        (self.site / "sample-data" / "v1").mkdir(parents=True)
        self.sample = self.site / "sample-data" / "v1" / "my-sample.xyz"
        self.sample.write_bytes(b"sample")
        self.sample_inode = self.sample.stat().st_ino
        self.address = "127.0.0.1"
        self.tag = "fixture-v1"
        self.archive = self.make_archive()
        base = f"https://github.com/{deploy.REPO}/releases/download/{self.tag}/"
        self.manifest = {"schema": 1, "tag": self.tag, "revision": "a" * 40,
                         "sha256": hashlib.sha256(self.archive).hexdigest()}
        self.assets = {name: {"state": "uploaded", "name": name, "browser_download_url": base + name}
                       for name in [deploy.ASSET, deploy.MANIFEST]}
        self.release = {"tag_name": self.tag, "draft": False, "prerelease": False,
                        "id": 42, "published_at": "2026-12-17T00:00:00Z",
                        "assets": list(self.assets.values())}

    def make_archive(self, extra=None):
        stream = io.BytesIO()
        with ZipFile(stream, "w") as out:
            for name in deploy.REQUIRED:
                out.writestr(name, b"\x00asm..." if name.endswith(".wasm") else b"new asset")
            if extra:
                out.writestr(extra, b"unexpected")
        return stream.getvalue()

    def get(self, url, _cap):
        if url.startswith("https://api.github.com/"):
            return json.dumps([self.release]).encode()
        if url.endswith(deploy.MANIFEST):
            return json.dumps(self.manifest).encode()
        if url.endswith(deploy.ASSET):
            return self.archive
        raise AssertionError(url)

    def install(self, check=False):
        with mock.patch.object(deploy, "get", side_effect=self.get):
            deploy.install(self.site, self.state, check, self.address)

    def assert_old(self):
        self.assertEqual((self.site / "index.html").read_bytes(), b"old index")
        self.assertTrue((self.site / "versions" / "old" / "index.html").is_file())
        self.assertFalse((self.state / "release.json").exists())
        self.assert_no_stage()

    def assert_no_stage(self):
        self.assertEqual(list(self.root.glob(deploy.STAGE_PREFIX + "*")), [])
        self.assertFalse((self.state / "pending.json").exists())
        self.assertEqual(self.sample.stat().st_ino, self.sample_inode)

    def test_atomic_success_removes_old_files_and_keeps_samples(self):
        def observe(site, ip):
            self.assertEqual(ip, self.address)
            self.assertEqual((site / "index.html").read_bytes(), b"new asset")
            self.assertFalse((site / "versions").exists())
            self.assertEqual(self.sample.read_bytes(), b"sample")

        with mock.patch.object(deploy, "healthy", side_effect=observe) as health:
            self.install()
            self.install()  # duplicate poll is a no-op
            self.assertEqual(health.call_count, 1)
        self.assertFalse((self.site / "stale.js").exists())
        self.assertEqual(json.loads((self.state / "release.json").read_text())["layout"], deploy.LAYOUT)
        self.assert_no_stage()

    def test_failed_https_restores_previous_site(self):
        with mock.patch.object(deploy, "healthy", side_effect=ValueError("wrong MIME")):
            with self.assertRaisesRegex(ValueError, "wrong MIME"):
                self.install()
        self.assert_old()

    def test_failed_checksum_leaves_previous_site(self):
        self.manifest["sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            self.install()
        self.assert_old()

    def test_reserved_paths_and_traversal_are_rejected(self):
        for path in ["../oops", "versions/one/index.html", "sample-data/v1/my-sample.xyz"]:
            with self.subTest(path=path):
                self.archive = self.make_archive(path)
                self.manifest["sha256"] = hashlib.sha256(self.archive).hexdigest()
                with self.assertRaisesRegex(ValueError, "unsafe ZIP"):
                    self.install()
                self.assert_old()

    def test_preflight_and_prerelease_do_not_change_site(self):
        with mock.patch.object(deploy, "healthy") as health:
            self.install(check=True)
            self.release["prerelease"] = True
            self.install()
            health.assert_not_called()
        self.assert_old()
        self.assertFalse((self.state / "pending.json").exists())

    def test_restart_recovers_an_interrupted_exchange(self):
        with mock.patch.object(deploy, "healthy", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.install()
        self.assertTrue((self.state / "pending.json").exists())
        self.assertEqual((self.site / "index.html").read_bytes(), b"new asset")
        with mock.patch.object(deploy, "healthy") as health:
            self.install()
            health.assert_called_once()
        self.assert_no_stage()

    def test_restart_recovers_an_interrupted_preparation(self):
        with mock.patch.object(deploy, "exchange", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.install()
        self.assertTrue((self.state / "pending.json").exists())
        self.release["draft"] = True
        self.install()
        self.assert_old()

    def test_wrong_bytes_fail_https_health_check(self):
        with mock.patch.object(deploy.subprocess, "run",
                               return_value=mock.Mock(stdout=b"bad bytes\ntext/html; charset=utf-8")):
            with self.assertRaisesRegex(ValueError, "incorrect HTTPS response"):
                deploy.healthy(self.site, self.address)


if __name__ == "__main__":
    unittest.main()
