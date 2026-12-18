#!/usr/bin/env python3
"""Exercise versioning and publishing in a disposable repository with a fake gh."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name)
        scripts = self.repo / "scripts"
        scripts.mkdir()
        for name in ["next-version.sh", "publish-release.sh"]:
            shutil.copy(ROOT / "scripts" / name, scripts)
        self.manifest = self.repo / "Cargo.toml"
        self.manifest.write_text('[workspace.package]\nversion = "0.2.0"\n')
        self.git("init", "-q")
        self.git("config", "user.name", "Release tests")
        self.git("config", "user.email", "tests@example.invalid")
        self.git("commit", "-qm", "base", "--allow-empty")

    def git(self, *args):
        subprocess.run(["git", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false",
                        *args], cwd=self.repo, check=True)

    def version(self):
        return subprocess.check_output(
            ["bash", "scripts/next-version.sh"], cwd=self.repo, text=True).strip()

    def test_patches_series_and_repeated_commits(self):
        self.assertEqual(self.version(), "0.2.0")
        for tag in ("v0.2.9", "v0.2.10", "v0.2.11-beta", "v0.1.90"):
            self.git("tag", tag)
        self.assertEqual(self.version(), "")
        self.git("commit", "-qm", "change", "--allow-empty")
        self.assertEqual(self.version(), "0.2.11")
        self.manifest.write_text('[workspace.package]\nversion = "0.3.0"\n')
        self.assertEqual(self.version(), "0.3.0")

    def test_publish_requires_all_platforms_and_a_fresh_tag(self):
        dist = self.repo / "dist"
        dist.mkdir()
        gh = self.repo / "gh"
        gh.write_text('#!/bin/bash\nif [[ $1 == api ]]; then echo "$REFS"; exit 0; fi\n'
                      'printf "%s\\n" "$@" > invocation\n')
        gh.chmod(0o755)
        env = dict(os.environ, PATH=f"{self.repo}:{os.environ['PATH']}", GITHUB_EVENT_NAME="push",
                   GITHUB_REF="refs/heads/main", GITHUB_SHA="a" * 40, SKYHAND_VERSION="0.2.1",
                   GITHUB_REPOSITORY="example/skyhand", REFS="", GH_TOKEN="")

        def publish(**overrides):
            return subprocess.run(["bash", "scripts/publish-release.sh"], cwd=self.repo,
                                  env={**env, **overrides}, capture_output=True, text=True)

        for suffix in ["linux-x86_64.deb", "linux-x86_64.tar.gz", "macos-aarch64.dmg",
                       "macos-x86_64.dmg", "windows-x86_64-setup.exe"]:
            self.assertNotEqual(publish().returncode, 0)
            (dist / f"Skyhand-0.2.1-{suffix}").write_bytes(suffix.encode())
        self.assertNotEqual(publish(GITHUB_EVENT_NAME="pull_request").returncode, 0)
        self.assertNotEqual(publish(GITHUB_REF="refs/heads/dev").returncode, 0)
        self.assertNotEqual(publish(REFS="refs/tags/v0.2.1").returncode, 0)
        self.assertFalse((dist / "invocation").exists())
        result = publish(REFS="refs/tags/v0.2.10")
        self.assertEqual(result.returncode, 0, result.stderr)
        args = (dist / "invocation").read_text().splitlines()
        self.assertEqual(args[:3], ["release", "create", "v0.2.1"])
        self.assertEqual(args[args.index("--target") + 1], env["GITHUB_SHA"])
        self.assertIn("SHA256SUMS", args)
        checksums = (dist / "SHA256SUMS").read_text().splitlines()
        self.assertEqual(len(checksums), 5)
        for line in checksums:
            expected, filename = line.split()
            self.assertIn(filename, args)
            self.assertEqual(expected, hashlib.sha256((dist / filename).read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
