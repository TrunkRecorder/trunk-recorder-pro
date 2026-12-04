"""Offline package/job/checkout fixtures; no downloads or release publication."""

import copy
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

import release_inventory as ri


class InventoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.repository_dir = tempfile.TemporaryDirectory()
        cls.checkout = Path(cls.repository_dir.name)
        cls.run_git("init", "--quiet")
        (cls.checkout / "Cargo.toml").write_text('[workspace.package]\nversion = "0.6.2"\n')
        cls.run_git("add", "Cargo.toml")
        cls.run_git("-c", "user.name=Inventory Fixture", "-c", "user.email=fixture@example.invalid",
                    "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Fixture")
        cls.sha = cls.run_git("rev-parse", "HEAD")
        cls.run_git("tag", "v0.6.2")
        cls.run_git("tag", "v0.6.2-rc.1")
        tree = cls.run_git("rev-parse", "HEAD^{tree}")
        other = cls.run_git("-c", "user.name=Inventory Fixture", "-c", "user.email=fixture@example.invalid",
                            "commit-tree", tree, "-p", cls.sha, "-m", "Other source")
        cls.run_git("tag", "v0.6.2-rc.2", other)

    @classmethod
    def tearDownClass(cls):
        cls.repository_dir.cleanup()

    @classmethod
    def run_git(cls, *args):
        return ri.git(cls.checkout, *args)

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.inputs = self.root / "jobs"
        self.inputs.mkdir()
        self.output = self.root / "dist"
        self.facts = self.facts_for()
        self.fixtures()

    def facts_for(self, ref="refs/heads/feature", package_version=None, **changes):
        args = dict(checkout=self.checkout, repository="Example/trunk-recorder-pro", source_commit=self.sha,
                    ref=ref, package_version=package_version or "0.6.2-dev." + self.sha[:7])
        args.update(changes)
        return ri.build_facts(**args)

    def fixtures(self, facts=None):
        facts = facts or self.facts
        for package in ri.PACKAGES:
            folder = self.inputs / ("pkg-" + package[1])
            folder.mkdir(exist_ok=True)
            (folder / ri.filename(facts["packageVersion"], package)).write_bytes(("final bytes for " + package[0]).encode())

    def generate(self):
        ri.assemble(self.facts, self.inputs, self.output)
        return json.loads((self.output / ri.INVENTORY).read_bytes())

    def mutate(self, change):
        inventory = self.generate()
        change(inventory)
        (self.output / ri.INVENTORY).write_bytes(ri.encode(inventory))
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            ri.validate(self.facts, self.output)

    def test_stable_prerelease_and_development(self):
        for ref, package_version, channel, tag in (
            ("refs/tags/v0.6.2", "0.6.2", "stable", "v0.6.2"),
            ("refs/tags/v0.6.2-rc.1", "0.6.2-rc.1", "prerelease", "v0.6.2-rc.1"),
            ("refs/pull/12/merge", "0.6.2-dev." + self.sha[:7], "development", None),
        ):
            with self.subTest(channel=channel):
                facts = self.facts_for(ref, package_version)
                self.assertEqual((facts["channel"], facts["tag"], facts["declaredVersion"]), (channel, tag, "0.6.2"))
                target = self.root / channel
                inputs = self.root / (channel + "-jobs")
                inputs.mkdir()
                original = self.inputs
                self.inputs = inputs
                self.fixtures(facts)
                ri.assemble(facts, inputs, target)
                ri.validate(facts, target)
                self.inputs = original

    def test_version_and_source_mismatches(self):
        for changes in (
            {"source_commit": "a" * 40}, {"source_commit": self.sha[:7]},
            {"ref": "refs/tags/v0.7.0", "package_version": "0.7.0"},
            {"ref": "refs/tags/v0.6.2", "package_version": "0.6.2-rc.1"},
            {"ref": "refs/tags/v0.6.2-rc.2", "package_version": "0.6.2-rc.2"},
            {"package_version": "0.6.2-dev.fffffff"}, {"package_version": "0.6.2"},
            {"repository": "https://github.com/Example/repo"}, {"repository": "Example/.."},
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.facts_for(**changes)

    def test_malformed_versions(self):
        for value in ("", "1.2", "v1.2.3", "01.2.3", "1.2.3-01", "1.2.3-rc.01", "1.2.3+", "1.2.3/../../bad", "1.2.3\n", "1.2.3-α"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                ri.version(value)
        for value in ("1.2.3", "1.2.3-0", "1.2.3-rc.1", "1.2.3+build.01", "1.2.3-rc.1+meta"):
            ri.version(value)

    def test_checkout_version_must_match_committed_version(self):
        manifest = self.checkout / "Cargo.toml"
        original = manifest.read_bytes()
        try:
            manifest.write_text('[workspace.package]\nversion = "0.7.0"\n')
            with self.assertRaisesRegex(ValueError, "committed source"):
                self.facts_for()
        finally:
            manifest.write_bytes(original)

    def test_deterministic_output_and_target_identities(self):
        inventory = self.generate()
        second = self.root / "repeated"
        ri.assemble(self.facts, self.inputs, second)
        for name in (ri.INVENTORY, ri.CHECKSUMS):
            self.assertEqual((self.output / name).read_bytes(), (second / name).read_bytes())
        entries = {a["id"]: a for a in inventory["artifacts"]}
        self.assertEqual(len(entries), 6)
        self.assertEqual(entries["browser"]["runtime"], "browser")
        self.assertIsNone(entries["browser"]["platform"])
        self.assertEqual(entries["browser"]["architectures"], ["wasm32"])
        self.assertEqual(entries["macos-app"]["architectures"], ["aarch64", "x86_64"])
        self.assertNotIn("compatibility", inventory)  # Omitted means unknown, never safe/compatible.
        lines = (self.output / ri.CHECKSUMS).read_text().splitlines()
        self.assertEqual(len(lines), 6)
        self.assertFalse(any(ri.INVENTORY in line or ri.CHECKSUMS in line for line in lines))

    def test_missing_job(self):
        import shutil
        shutil.rmtree(self.inputs / "pkg-macos")
        with self.assertRaisesRegex(ValueError, "job artifacts"):
            self.generate()
        self.assertFalse(self.output.exists())

    def test_extra_job(self):
        (self.inputs / "pkg-unknown").mkdir()
        with self.assertRaisesRegex(ValueError, "job artifacts"):
            self.generate()

    def test_missing_package(self):
        next((self.inputs / "pkg-macos").iterdir()).unlink()
        with self.assertRaisesRegex(ValueError, "packages in"):
            self.generate()

    def test_duplicate_hidden_by_flattening_is_rejected(self):
        browser = next((self.inputs / "pkg-browser").iterdir())
        (self.inputs / "pkg-macos" / browser.name).write_bytes(browser.read_bytes())
        with self.assertRaisesRegex(ValueError, "duplicate or extra"):
            self.generate()

    def test_wrong_version_filename(self):
        path = next((self.inputs / "pkg-browser").iterdir())
        path.rename(path.with_name(path.name.replace("0.6.2", "0.6.1")))
        with self.assertRaises(ValueError):
            self.generate()

    def test_empty_package(self):
        next((self.inputs / "pkg-browser").iterdir()).write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "empty or oversized package"):
            self.generate()
        self.assertFalse(self.output.exists())

    def test_symlinks_directories_and_paths(self):
        path = next((self.inputs / "pkg-browser").iterdir())
        path.unlink()
        path.symlink_to(self.checkout / "Cargo.toml")
        with self.assertRaisesRegex(ValueError, "regular file"):
            self.generate()
        path.unlink()
        path.mkdir()
        with self.assertRaisesRegex(ValueError, "regular file"):
            self.generate()
        path.rmdir()
        path.with_name("bad\nfile.zip").write_bytes(b"bad")
        with self.assertRaises(ValueError):
            self.generate()

    def test_input_symlink_directory(self):
        alias = self.root / "alias"
        alias.symlink_to(self.inputs, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular directory"):
            ri.assemble(self.facts, alias, self.output)

    def test_output_must_be_new_and_separate(self):
        self.output.mkdir()
        with self.assertRaisesRegex(ValueError, "already exist"):
            self.generate()
        self.output.rmdir()
        with self.assertRaisesRegex(ValueError, "separate"):
            ri.assemble(self.facts, self.inputs, self.inputs / "dist")

    def test_invalid_inventory_fields(self):
        original = self.generate()
        for key, value in (("schemaVersion", 2), ("schemaVersion", True), ("repository", "Other/repo"),
                           ("sourceCommit", "a" * 40), ("tag", "v0.6.2"), ("channel", "stable"),
                           ("packageVersion", "0.6.2"), ("declaredVersion", "0.6.1"),
                           ("compatibility", {"safe": True})):
            inventory = copy.deepcopy(original)
            inventory[key] = value
            (self.output / ri.INVENTORY).write_bytes(ri.encode(inventory))
            with self.subTest(key=key, value=value), self.assertRaisesRegex(ValueError, "inventory differs"):
                ri.validate(self.facts, self.output)

    def test_artifact_filename_size_hash_and_mapping(self):
        original = self.generate()
        for key, value in (("filename", "../escape.zip"), ("size", 1), ("sha256", "0" * 64),
                           ("id", "linux-x86_64"), ("platform", "linux"), ("architectures", ["x86_64"])):
            inventory = copy.deepcopy(original)
            inventory["artifacts"][0][key] = value
            (self.output / ri.INVENTORY).write_bytes(ri.encode(inventory))
            with self.subTest(key=key), self.assertRaises(ValueError):
                ri.validate(self.facts, self.output)

    def test_duplicate_inventory_identity(self):
        self.mutate(lambda doc: doc["artifacts"].__setitem__(1, doc["artifacts"][0]))

    def test_missing_inventory_field(self):
        self.mutate(lambda doc: doc.pop("schemaVersion"))

    def test_altered_package_bytes(self):
        inventory = self.generate()
        path = self.output / inventory["artifacts"][0]["filename"]
        path.write_bytes(b"wrong bytes")
        with self.assertRaisesRegex(ValueError, "package bytes"):
            ri.validate(self.facts, self.output)

    def test_extra_file_in_candidate(self):
        self.generate()
        (self.output / "unexpected.zip").write_bytes(b"extra")
        with self.assertRaisesRegex(ValueError, "too many entries"):
            ri.validate(self.facts, self.output)

    def test_missing_metadata_and_wrong_checksums(self):
        self.generate()
        (self.output / ri.CHECKSUMS).write_bytes(b"incorrect\n")
        with self.assertRaisesRegex(ValueError, "SHA256SUMS differs"):
            ri.validate(self.facts, self.output)
        (self.output / ri.CHECKSUMS).unlink()
        with self.assertRaisesRegex(ValueError, "missing"):
            ri.validate(self.facts, self.output)

    def test_malformed_duplicate_and_oversized_json(self):
        self.generate()
        for raw in (b"{", b'{"schemaVersion":1,"schemaVersion":1}', b" " * ((64 << 10) + 1), b"[" * 2000 + b"]" * 2000):
            (self.output / ri.INVENTORY).write_bytes(raw)
            with self.subTest(raw=raw[:40]), self.assertRaises(ValueError):
                ri.validate(self.facts, self.output)

    def test_metadata_symlink_and_checksum_bound(self):
        self.generate()
        sums = self.output / ri.CHECKSUMS
        sums.write_bytes(b"x" * ((16 << 10) + 1))
        with self.assertRaisesRegex(ValueError, "size limit"):
            ri.validate(self.facts, self.output)
        sums.unlink()
        sums.symlink_to(self.checkout / "Cargo.toml")
        with self.assertRaisesRegex(ValueError, "regular file"):
            ri.validate(self.facts, self.output)

    def test_directory_enumeration_is_bounded(self):
        for i in range(9):
            (self.inputs / ("unexpected-" + str(i))).mkdir()
        with self.assertRaisesRegex(ValueError, "too many entries"):
            self.generate()

    def test_cli_round_trip_and_failure(self):
        args = ["python3", str(Path(ri.__file__)), "generate", "--checkout", str(self.checkout),
                "--repository", self.facts["repository"], "--source-commit", self.sha,
                "--ref", "refs/heads/feature", "--package-version", self.facts["packageVersion"],
                "--directory", str(self.output)]
        result = subprocess.run(args + ["--artifacts", str(self.inputs)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        args[2] = "validate"
        result = subprocess.run(args, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        (self.output / ri.INVENTORY).write_bytes(b"{}\n")
        result = subprocess.run(args, capture_output=True, text=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn("inventory differs", result.stderr)


if __name__ == "__main__":
    unittest.main()
