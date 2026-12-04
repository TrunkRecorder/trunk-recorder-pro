#!/usr/bin/env python3
"""Assemble or validate CI's six packages and release-inventory.json (Linux, Python 3.11+).

Only build facts and final package bytes are recorded. This is not an updater,
compatibility assessment, signature verifier or installed-build identifier.
See docs/developer/release-inventory.md for the contract and commands.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parent.parent
INVENTORY = "release-inventory.json"
CHECKSUMS = "SHA256SUMS"
# package.sh's outputs, grouped by their Actions artifact before any flattening.
# id, job kind, runtime, platform, architectures, format, filename suffix
PACKAGES = (
    ("browser", "browser", "browser", None, ["wasm32"], "zip", "browser.zip"),
    ("linux-aarch64", "linux-aarch64", "native", "linux", ["aarch64"], "tar.gz", "linux-aarch64.tar.gz"),
    ("linux-x86_64", "linux-x86_64", "native", "linux", ["x86_64"], "tar.gz", "linux-x86_64.tar.gz"),
    ("macos-app", "macos", "native", "macos", ["aarch64", "x86_64"], "dmg", "macos.dmg"),
    ("macos-cli", "macos", "native", "macos", ["aarch64", "x86_64"], "tar.gz", "macos-universal.tar.gz"),
    ("windows-x86_64", "windows-x86_64", "native", "windows", ["x86_64"], "zip", "windows-x86_64.zip"),
)
VERSION = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def version(value):
    require(isinstance(value, str) and len(value) <= 128, "invalid version")
    match = VERSION.fullmatch(value)
    require(match is not None, "invalid SemVer: " + value)
    pre = match.group(4)
    require(not pre or all(not part.isdigit() or part == "0" or not part.startswith("0") for part in pre.split(".")),
            "leading zero in prerelease version")
    return pre


def git(checkout, *args):
    return subprocess.run(["git", "-C", str(checkout), *args], check=True,
                          capture_output=True, text=True, timeout=15).stdout.strip()


def build_facts(checkout, repository, source_commit, ref, package_version):
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+", repository) is not None
            and len(repository) <= 201 and repository.split("/")[1] not in (".", ".."), "invalid repository")
    require(re.fullmatch(r"[0-9a-f]{40}", source_commit) is not None, "source commit must be a full lowercase Git SHA-1")
    require(git(checkout, "rev-parse", "HEAD") == source_commit, "source commit differs from checkout HEAD")
    declared = tomllib.loads(git(checkout, "show", "HEAD:Cargo.toml"))["workspace"]["package"]["version"]
    version(declared)
    require(tomllib.loads((checkout / "Cargo.toml").read_text())["workspace"]["package"]["version"] == declared,
            "Cargo version differs from committed source")
    prerelease = version(package_version)
    require(ref.startswith("refs/") and len(ref) <= 512 and not any(ord(c) < 32 for c in ref), "invalid source ref")
    tag = None
    channel = "development"
    if ref.startswith("refs/tags/v"):
        tag = ref.removeprefix("refs/tags/")
        require(package_version == tag[1:], "package version differs from tag")
        require(package_version == declared or package_version.startswith(declared + "-"), "tag differs from Cargo version")
        require(git(checkout, "rev-parse", "--verify", ref + "^{commit}") == source_commit, "tag points to a different source commit")
        channel = "prerelease" if prerelease else "stable"
    else:
        require(package_version == declared + "-dev." + source_commit[:7], "development package version differs from source/Cargo version")
    return {"schemaVersion": 1, "repository": repository, "sourceCommit": source_commit,
            "declaredVersion": declared, "packageVersion": package_version, "tag": tag, "channel": channel}


def directory(path):
    require(stat.S_ISDIR(path.lstat().st_mode), "not a regular directory: " + str(path))
    entries = {}
    for entry in path.iterdir():
        require(len(entries) < 8, "too many entries in package directory")
        entries[entry.name] = entry
    return entries


def regular(path):
    require(stat.S_ISREG(path.lstat().st_mode), "not a regular file: " + str(path))


def open_regular(path):
    # The CI assembly runs on Linux. Do not follow a link substituted after lstat.
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        require(stat.S_ISREG(os.fstat(fd).st_mode), "not a regular file: " + str(path))
        return os.fdopen(fd, "rb")
    except BaseException:
        os.close(fd)
        raise


def bounded_read(path, limit):
    with open_regular(path) as source:
        value = source.read(limit + 1)
    require(len(value) <= limit, "metadata exceeds size limit: " + path.name)
    return value


def filename(package_version, package):
    return "trunk-pro-" + package_version + "-" + package[-1]


def input_packages(root, package_version):
    groups = directory(root)
    expected_groups = {"pkg-" + p[1] for p in PACKAGES}
    require(set(groups) == expected_groups, "missing or extra package job artifacts")
    paths = {}
    for group, path in sorted(groups.items()):
        files = directory(path)
        wanted = {filename(package_version, p) for p in PACKAGES if "pkg-" + p[1] == group}
        # Check every job before copying: merge-multiple can hide duplicate names.
        require(set(files) == wanted, "wrong, missing, duplicate or extra packages in " + group)
        for name, file in files.items():
            regular(file)
            require(name not in paths, "duplicate package filename: " + name)
            paths[name] = file
    return paths


def describe(facts, paths):
    artifacts = []
    for package in PACKAGES:
        identity, _, runtime, platform, architectures, form, _ = package
        name = filename(facts["packageVersion"], package)
        path = paths[name]
        regular(path)
        digest = hashlib.sha256()
        size = 0
        with open_regular(path) as source:
            while block := source.read(1 << 20):
                size += len(block)
                digest.update(block)
        require(0 < size <= 9_007_199_254_740_991, "empty or oversized package: " + name)
        artifacts.append({"id": identity, "runtime": runtime, "platform": platform,
                          "architectures": architectures, "format": form, "filename": name,
                          "size": size, "sha256": digest.hexdigest()})
    return {**facts, "artifacts": artifacts}


def encode(value):
    return (json.dumps(value, ensure_ascii=True, sort_keys=True, indent=2, allow_nan=False) + "\n").encode("ascii")


def checksums(inventory):
    return "".join(f'{a["sha256"]}  {a["filename"]}\n' for a in sorted(inventory["artifacts"], key=lambda a: a["filename"])).encode("ascii")


def assemble(facts, artifacts, output):
    require(not output.exists() and not output.is_symlink(), "output must not already exist")
    require(not output.resolve().is_relative_to(artifacts.resolve())
            and not artifacts.resolve().is_relative_to(output.resolve()), "input and output must be separate")
    paths = input_packages(artifacts, facts["packageVersion"])
    output.parent.mkdir(parents=True, exist_ok=True)
    # Validate and hash the bytes to be published, after signing/notarization.
    # Stage everything before exposing a completed candidate directory.
    with tempfile.TemporaryDirectory(prefix=".release-inventory-", dir=output.parent) as temporary:
        stage = Path(temporary) / "dist"
        stage.mkdir()
        for name, source in paths.items():
            with open_regular(source) as incoming, (stage / name).open("xb") as outgoing:
                shutil.copyfileobj(incoming, outgoing)
        inventory = describe(facts, {name: stage / name for name in paths})
        (stage / INVENTORY).write_bytes(encode(inventory))
        (stage / CHECKSUMS).write_bytes(checksums(inventory))
        validate(facts, stage)
        stage.rename(output)


def unique_keys(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON key: " + key)
        result[key] = value
    return result


def validate(facts, output):
    files = directory(output)
    wanted = {filename(facts["packageVersion"], p) for p in PACKAGES}
    require(set(files) == wanted | {INVENTORY, CHECKSUMS}, "wrong, missing, duplicate or extra files in candidate")
    for path in files.values():
        regular(path)
    raw = bounded_read(files[INVENTORY], 64 << 10)
    try:
        inventory = json.loads(raw, object_pairs_hook=unique_keys)
    except RecursionError:
        raise ValueError("inventory JSON nesting exceeds parser limit") from None
    expected = describe(facts, files)
    # Comparing canonical JSON also distinguishes bool from int and rejects extra
    # fields, wrong schema/types, duplicated identities and invented build facts.
    require(encode(inventory) == encode(expected), "inventory differs from verified build facts or package bytes")
    require(raw == encode(expected), "inventory is not in deterministic canonical form")
    require(bounded_read(files[CHECKSUMS], 16 << 10) == checksums(expected), "SHA256SUMS differs from package bytes/allowlist")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("generate", "validate"))
    parser.add_argument("--checkout", type=Path, default=ROOT)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--ref", required=True)
    parser.add_argument("--package-version", required=True)
    parser.add_argument("--artifacts", type=Path, help="generate: unmerged pkg-* job directories")
    parser.add_argument("--directory", type=Path, required=True, help="candidate output directory (new for generate)")
    args = parser.parse_args()
    try:
        facts = build_facts(args.checkout, args.repository, args.source_commit, args.ref, args.package_version)
        if args.command == "generate":
            require(args.artifacts is not None, "generate requires --artifacts")
            assemble(facts, args.artifacts, args.directory)
        else:
            require(args.artifacts is None, "validate does not take --artifacts")
            validate(facts, args.directory)
    except (ValueError, OSError, KeyError, TypeError, subprocess.SubprocessError) as error:
        print("release inventory: " + str(error), file=sys.stderr)
        return 1
    print("release inventory: " + args.command + " passed (6 packages, " + facts["channel"] + ")")
    return 0


if __name__ == "__main__":
    sys.exit(main())
