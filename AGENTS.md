# AGENTS.md

Notes for coding agents working in this repository. They point at the project's own docs; where the two disagree,
the docs win. Claude Code reads `CLAUDE.md`, so provide this file to it explicitly.

## What this is

Trunk Recorder Pro records the calls on trunked and conventional radio systems: a Rust rewrite of Trunk Recorder,
one program with a browser interface built in. [README.md](README.md) says what it records and with which radios.

## Read first

[docs/developer/architecture.md](docs/developer/architecture.md) is the canonical description of the code. Read §1
(crates and threads) and §15 (where things live, by concern), then the section your change touches: §2 samples to a
saved call · §3 channelizer · §4 DSP chains · §5 trunking messages · §6 recorders · §7 buffering · §8 plugins ·
§9 data objects · §10 config file · §11 time and ids · §12 dashboard measurements · §13 browser build · §14 interface
protocol. Then [docs/developer/README.md](docs/developer/README.md) (building, code layout, CPU cost) and
[docs/developer/testing.md](docs/developer/testing.md) (which tests a change needs, and the house rules).

## Build and test, as CI does

Tools and order: [Building](docs/developer/README.md#building). Build the interface before the binary, which embeds
`web/dist`. CI (`.github/workflows/build.yml`) runs the following in its web and test jobs:

```bash
(cd web && npm ci && npm run schema -- --check && npm run wasm && npm test && npm run build && npm run build:web)
cargo test --release --workspace --locked
cargo check --release -p trunk-web --target wasm32-unknown-unknown --locked
```

- PostgreSQL tests: [testing.md](docs/developer/testing.md#the-call-store-on-postgresql). CPU cost gate
  (`perf/gate.py`, fails a stage more than 2 % over `perf/baseline.json`): [CPU cost](docs/developer/README.md#cpu-cost).
- Decoding changes: the public corpus, [The corpus](docs/developer/testing.md#the-corpus). `captures/` and
  `captures/regress.sh` are not in git.

## House rules

[testing.md](docs/developer/testing.md#house-rules), in short: never run `cargo fmt` (the code is hand-formatted);
docs change in the same pull request; a dashboard feature users rely on gets an assertion; a change that moves
decoding results says so. [CHANGELOG.md](CHANGELOG.md) has an `## [Unreleased]` section; its contents become
release notes. A change to what a plugin, an interface or an app is sent or sends also goes in
[docs/developer/updating.md](docs/developer/updating.md), as what its author must change.

## Approach

Avoid bolt-on solutions and do not add duplication. sometime it is better to rearchitect an approach. We are looking for holistic solutions
and it would be better to use common data objects, and creating abstractions, so always look for where else something similar is 
being done and see if it makes sense to build a common, shared solution that works for both components.


## Generated: regenerate, don't hand-edit

The npm commands run in `web/`.

- `docs/api/protocol.schema.json`: `npm run schema`, from `web/src/protocol.ts`, with the config's ranges from `web/src/limits.gen.ts`.
- `web/src/limits.gen.ts` (the config's number ranges, from `crates/trunk-app/src/limits.rs`, their one home): `TRP_WRITE=1 cargo test -p trunk-app the_webs_limits_are_these`, then `npm run schema`.
- `web/src/web/pkg/`, `web/dist/`, `web/dist-web/`: `npm run wasm`, `npm run build`, `npm run build:web` (not in git).
- `docs/img/shots/`: `npm run shots`, a release step.
- `corpus/expected/`: `target/release/trunk-pro tool corpus run --out /tmp/after --bless next`
  ([corpus/README.md](corpus/README.md#expected-output)).
- `packaging/macos/dmg/background.tiff` and `DS_Store`: `packaging/macos/dmg/make.py`, from `background.svg`.
- `perf/baseline.json`: update deliberately when CPU counts change; see [CPU cost](docs/developer/README.md#cpu-cost).

## Leave alone unless the task is about them

The release steps ([Releasing](docs/developer/README.md#releasing)), the CI workflows and their pinned versions,
and the plugin SDK's `version` and `API_VERSION` in `crates/trunk-recorder-plugin`.

## Pull requests

A title that says what changes, often `Area: what changes`. The body says what changed and why, the commands run
with their results, and what wasn't run or measured. Say when an AI assistant wrote it.
