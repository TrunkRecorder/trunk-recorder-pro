# trunk-recorder-plugin

Write plugins for [Trunk Recorder Pro](https://github.com/TrunkRecorder/trunk-recorder-pro)
in Rust.

A plugin is a small program of its own. The recorder starts it, tells it what
happens (a call starts, a recorded call lands on disk, a radio registers, …),
and stops it. Plugins watch; they don't change what gets recorded. Uploaders
(OpenMHz, Broadcastify), streamers, loggers and notifiers are all plugins.

The recorder and a plugin talk in JSON lines over stdin and stdout, so a
plugin can be written in any language. This crate is the Rust side of that
protocol, plus an SDK that does the plumbing for you:

- **`Plugin` and `run`**: implement a trait, call `run` from `main`. The SDK
  reads the recorder's messages, parses your settings and answers `--describe`.
- **Settings forms**: derive `JsonSchema` on your settings struct, and the
  recorder draws a form for it on its Plugins page.
- **`CallQueue`**: an upload queue with retries and backoff, which saves the
  calls still waiting at shutdown and picks them up at the next start. It
  reports its own health to the recorder's dashboard: queue depth, upload
  time, and whether the service is up, degraded or down (name it with
  `QueueOptions::endpoint`).
- **`Host::metrics`**: report the same yourself (`Metrics`: queue, timing,
  bytes sent, the services you talk to, and any figures of your own in
  `extra`) when you don't use the queue.
- **`Talkgroups`** and **`TalkgroupFilter`**: a system's talkgroups as the
  uploaders pick them (every one, only some, all but some), its settings form
  and checks; and the allow and deny lists it comes to: numbers, ranges
  (`1000-1099`) and patterns (`507*`).
- **`Multipart`**: a `multipart/form-data` body for any HTTP client.
- **`testing`**: run a plugin without the recorder, and a mock web server to
  point it at.

```rust
use trunk_recorder_plugin::{ConcludedCall, Host, Manifest, NoConfig, Outcome, Plugin, Setup, Topic};

struct Hello { host: Host }

impl Plugin for Hello {
    type Config = NoConfig;
    type SystemConfig = NoConfig;
    fn manifest() -> Manifest {
        Manifest { name: "Hello".into(), subscribe: vec![Topic::CallConcluded], ..trunk_recorder_plugin::manifest!() }
    }
    fn start(host: Host, _: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
        Ok(Hello { host })
    }
    fn call_concluded(&mut self, call: ConcludedCall) {
        self.host.info(format!("TG {} for {} ms", call.call.talkgroup, call.call.audio_ms()));
        self.host.call_result(&call.path, Outcome::Ok, "", "");
    }
}

fn main() {
    trunk_recorder_plugin::run::<Hello>();
}
```

## Getting started

Start from the [plugin template](https://github.com/TrunkRecorder/trunk-plugin-template).
It's a working plugin with tests, CI and a release workflow that builds for
every platform the recorder runs on.

The guide is [Writing plugins](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/plugins/writing-plugins.md):
the template, how a plugin runs, the settings form, testing, releasing and the
registry. The reference pages beside it list
[every event](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/developer/plugins/events.md)
and [every protocol message](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/developer/plugins/protocol.md),
and [Writing an uploader](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/developer/plugins/uploading.md)
covers `CallQueue`, `Attempt` and node health reports.

Complete plugins to learn from:
[OpenMHz](https://github.com/TrunkRecorder/trunk-plugin-openmhz),
[Broadcastify Calls](https://github.com/TrunkRecorder/trunk-plugin-broadcastify),
[Rdio Scanner](https://github.com/TrunkRecorder/trunk-plugin-rdioscanner),
[simplestream](https://github.com/TrunkRecorder/trunk-plugin-simplestream) and
[upload-script](https://github.com/TrunkRecorder/trunk-plugin-upload-script).

## Features

`sdk` (on by default) is everything for writing a plugin. The recorder itself
uses only the protocol types, with `default-features = false`.

## Recorded calls

`host.calls(CallsQuery { talkgroup: Some(101), ..Default::default() })` asks the recorder for
recorded calls (by system, talkgroup, radio and time, a page at a time); the page arrives at
`Plugin::calls(request, page)` with the request number it returned. A `CallsPage` is `entries`, `next` (present when more calls remain: put it in the next query's `cursor`) and `error` (the call store is off: the page is the recent calls alone). The recorder answers from its call store, the
latest calls included. On the wire the request number rides beside the query and the page: `{"type":"calls.query","request":1,"talkgroup":101}` and `{"type":"calls","request":1,"entries":[...],"next":"..."}`. (Since SDK 0.9.0.)

## Node health reports

Subscribe to `totals` and the recorder sends every series it measures as running totals, with the
sites, conventional channels and radios they're of, every 10 s (`Plugin::totals`). The `health` module turns them into
a [node health report](https://github.com/TrunkRecorder/trunk-recorder-pro/blob/main/docs/api/node-health.md)
for a service: `History` keeps the totals, a `Reporter` per node says when its report is due (a
random point in each interval, jittered) and makes it, and is told how the send went
(`delivered`, `failed`). (Since SDK 0.12.0.)

## Versions

The crate follows semver. The protocol's `API_VERSION` is separate: it changes
only when an older recorder can't run a newer plugin.

## License

Either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option,
so your plugin can be licensed however you like. (The recorder itself is
GPL-3.0.)
