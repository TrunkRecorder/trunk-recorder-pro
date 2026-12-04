# Release inventory

`release-inventory.json` is a versioned packing list for the six packages produced
by `packaging/package.sh`. It records the build's declared version, package
version, source repository/commit, tag/channel, and each package's identity, byte
size and SHA-256. [The JSON schema](release-inventory.schema.json) describes v1.
It does not change the recorder's version reporting or install anything.

## Where it runs

```mermaid
flowchart TD
    Source[Checked-out source and Cargo version] --> Build[Existing native and browser builds]
    Build --> Packages[Five pkg-* job artifacts containing six packages]
    Packages --> Inventory[Validate complete package set and hash final bytes]
    Source --> Inventory
    Inventory --> Candidate[release-candidate CI artifact: packages, SHA256SUMS, inventory]
    Candidate --> Branch[Branch, PR or manual run: inspect candidate only]
    Candidate --> Tag[Existing v* tag release gate, including screenshots]
    Tag --> Validate[Revalidate downloaded candidate]
    Validate --> Release[Existing GitHub release: packages, checksums, inventory, Markdown notes]
```

The `meta` job runs the offline fixtures. The `inventory` job downloads each
`pkg-*` artifact into its own directory, checks the exact file set, and only then
assembles a candidate. Keeping those directories separate prevents duplicate
filenames from being silently overwritten during a merged download. A missing,
empty, wrong-version or unexpected package fails the job. Symlinks, directories
in place of files, and filenames outside the allowlist also fail.

The hashes describe the final archives, after any existing macOS signing and
notarization. Both metadata files use the same six-package allowlist;
`SHA256SUMS` covers only packages. Neither metadata file hashes itself or the
other. Packages retain their existing names, contents and formats. The new
inventory is an additional release asset.

The release job consumes that candidate and revalidates it before publishing.
It retains the existing tag condition, screenshot prerequisite, permissions,
Markdown changelog notes, prerelease flag and site notification. Branch/PR runs
and manual dispatch on a branch upload the candidate without creating a release.
Push triggers remain `main`/`rust-core` and `v*` tags; use **Actions → build → Run
workflow**, selecting the feature branch, to test another branch before a PR.

For a contribution developed on a fork, the candidate first proves the workflow
on that fork. Upstream starts producing inventories only after the contribution
is merged into upstream and a subsequent build/release runs the updated workflow.
Existing releases are not rewritten or required to gain an inventory.

## Identity and versions

| Field | Meaning |
|---|---|
| `schemaVersion` | Integer `1`; a consumer must recognize the schema before interpreting it. |
| `repository` | Actual workflow repository (`GITHUB_REPOSITORY`), `owner/repository`, without a URL or `.git` normalization. A fork is recorded as that fork. |
| `sourceCommit` | Full lowercase commit SHA of the checked-out source; must equal `GITHUB_SHA`. A PR run describes its checked-out merge commit, not an assumed PR head. |
| `declaredVersion` | `[workspace.package].version` from committed `Cargo.toml`, also checked against the working file. This is what native/browser code currently reports. |
| `packageVersion` | Existing workflow/package version: tag without `v`, or `<declaredVersion>-dev.<first-seven-commit-characters>`. |
| `tag` | Exact `v*` tag name, or `null` for a development candidate. The tag must resolve to `sourceCommit`. |
| `channel` | `stable`, `prerelease` or `development`; describes the build kind, not publisher authentication. |
| `artifacts` | Six records sorted by `id`, described below. |

For example, source declaring `0.6.2` can produce a development package named
`trunk-pro-0.6.2-dev.abcdef0-linux-x86_64.tar.gz`, while `--version` still reports
`0.6.2`. A `v0.6.2-rc.1` tag can similarly package that source as `0.6.2-rc.1`.
V1 records these intentional differences instead of claiming the executable
reports the package version. SemVer must be valid, and tag/package/Cargo/source
relationships must follow the existing workflow's rules.

Each artifact has `id`, `runtime`, `platform`, `architectures`, `format`,
`filename`, positive integer `size` in bytes and lowercase 64-hex `sha256`.

| id | runtime / platform | architectures | format / filename suffix |
|---|---|---|---|
| `browser` | browser / `null` | wasm32 | zip / `browser.zip` |
| `linux-aarch64` | native / linux | aarch64 | tar.gz / `linux-aarch64.tar.gz` |
| `linux-x86_64` | native / linux | x86_64 | tar.gz / `linux-x86_64.tar.gz` |
| `macos-app` | native / macos | aarch64, x86_64 | dmg / `macos.dmg` |
| `macos-cli` | native / macos | aarch64, x86_64 | tar.gz / `macos-universal.tar.gz` |
| `windows-x86_64` | native / windows | x86_64 | zip / `windows-x86_64.zip` |

Every filename is `trunk-pro-<packageVersion>-<suffix>`. Browser `wasm32` is a
runtime target, not a native OS/CPU package. The two macOS records distinguish the
universal app and CLI distribution.

JSON uses ASCII escaping, two-space indentation, sorted object keys, the artifact
order above and one final newline. Checksums are sorted by filename and use
`<sha256><two spaces><filename><newline>`. No clock, run ID, absolute path or
temporary filename is included. Repeating generation for the same facts and
package bytes produces identical metadata; this does not promise reproducible
archive bytes across separate builds.

## Generate and validate

Python 3.11+ and Git on Linux are sufficient; no network, credential or third-party Python
package is required. `packages/` must contain precisely `pkg-browser`,
`pkg-linux-aarch64`, `pkg-linux-x86_64`, `pkg-macos` and `pkg-windows-x86_64`, each
containing its expected package files. `dist/` must not already exist.

```bash
python3 -B -m unittest discover -s scripts -p test_release_inventory.py
python3 scripts/release_inventory.py generate --artifacts packages --directory dist \
  --repository "$GITHUB_REPOSITORY" --source-commit "$GITHUB_SHA" \
  --ref "$GITHUB_REF" --package-version "$VERSION"
python3 scripts/release_inventory.py validate --directory dist \
  --repository "$GITHUB_REPOSITORY" --source-commit "$GITHUB_SHA" \
  --ref "$GITHUB_REF" --package-version "$VERSION"
```

`--checkout` optionally selects the checkout used to verify source/Cargo/tag
facts. Validation compares the full canonical inventory to independently supplied
build facts and freshly hashed package bytes, then checks `SHA256SUMS` against the
same allowlist. It rejects duplicate JSON keys, unsupported schema versions,
incorrect field types, missing/extra fields or records, path-bearing filenames,
changed packages and malformed/noncanonical metadata. Generation stages and
validates all output before exposing the candidate directory.

## Consumer and trust boundary

This contribution produces metadata; it adds no updater consumer or new runtime
protocol. Existing release discovery and Markdown browsing remain available when
an inventory is absent. A future consumer must distinguish absent metadata,
unsupported schemas and invalid metadata. None establishes compatibility or
permission to install. V1 defines no compatibility declarations: database,
configuration, plugin API, migration and rollback requirements remain unknown
until separately reviewed, versioned declarations and consumer rules exist.

The source/platform mapping is an assertion by the build workflow; the script
does not inspect executable internals or establish what is installed locally.
A checksum beside its package detects inconsistency against that checksum, not
an independent publisher identity. The repository field and channel are claims,
not a trust root. A future authenticated downloader, archive verifier or updater
must establish its own source/trust policy and validate bytes before use.
Containers and other deployment formats are outside this inventory.
