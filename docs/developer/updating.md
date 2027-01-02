# Updating a plugin or an app

What to change in a plugin, an interface or an app (Trunk Monitor, a companion app) when the recorder's wire
changes, newest first. Each section is a checklist: what was sent before, what is sent now, and what to do. The
reference for every message stays where it is: [the API](../api/README.md) and its `protocol.ts` / `/api/schema`
for interfaces and apps, [Plugin events](plugins/events.md) and [Plugin protocol](plugins/protocol.md) for plugins.
`CHANGELOG.md` says why each change was made.

`hello.version` (or `GET /api/version`) says which recorder an interface or app is talking to.

## Unreleased

### Plugins, interfaces and apps

**A call says when it's private**: `unit_to_unit`, `true` when its `talkgroup` is a radio, not a group: a private call to that radio, or
its telephone call ([call JSON](../guides/recordings.md)). `talkgroup` is as it always was, and nothing said so. It is in the JSON file,
`call.concluded`, `call.start`, `call.update` and `call.end`, and every call the API answers with, and absent on every other call. The
calls of an interface's `status` have it as `unitToUnit`. On conventional DMR and NXDN channels it is told too, but not of a call
whose channel row files it under a TG Number of its own. A plugin that sends calls to a service that takes only talkgroups should skip these.
Don't go by the size of `talkgroup`: a TETRA talkgroup and a radio ID are both 24 bits.
A plugin built on SDK 0.28.0 or before finds it in `CallRecord::extra` (a live call's `CallInfo` has no `extra`: it needs the next SDK).
Code that builds a `CallRecord` or `CallInfo` itself needs `unit_to_unit: false`, or `..Default::default()`.

### Interfaces and apps

**Recording rules have `normalizeBy`** ([`recording`](../configuration/recording.md)), the top level's and each system's: `call` (as it was)
or `transmission`, what `normalizeAudio` brings to one loudness by itself. An app that writes the rules keeps it. Nothing else has to change.

## Recorder 0.9.0 (SDK 0.28.0)

### Plugins, interfaces and apps

**What a call's `vocoder` can be has changed** ([call JSON](../guides/recordings.md)): `standard`, `radio`, `enhanced` or `mbelib`. `fixed` is
gone, and isn't sent any more; calls already saved still say it. P25 Phase 1 and ProVoice calls say `radio` unless someone chose another. P25 Phase 2, DMR and NXDN calls, always `enhanced` before, say what
their system is set to (`enhanced` unless someone changed it). If you only show it, there is nothing to change. If you compare it with `fixed`, take the four.

**A call's record says how many voice frames never arrived**: `lost_frames`, and the same in each of `errorList` and of
`copies` (that copy's own) ([call JSON](../guides/recordings.md)). It is in the JSON file, `call.concluded` and every call the API answers with. Nothing
to change. Absent isn't 0: it means it isn't known. The other counts are as they were: of the frames that came. Code that
builds a `CallRecord`, `ErrorInterval` or `CallCopy` itself, in a test say, needs `lost_frames: None`, or `..Default::default()`.

**A voice frame's `lost` is told for DMR, NXDN, ProVoice and TETRA too**, not P25 alone ([`voice`](plugins/events.md#voice)). Nothing to change.

### Interfaces and apps

**A frequency says its sites**: `radioQuery` `freqs` answers each of `rows` and `outOfBand` with `sites`, names, the latest
heard first ([API](../api/README.md)). Nothing to change. Empty: a system of one site, `siteActivity` off, or no call yet on
this version.

### Plugins

**A signal heard as a lone beep is sent**: `tone_pattern` with `pattern` `beep`, which never came before
([`tone_pattern`](plugins/events.md#tone_pattern)). It is a Beep signal, or a Long tone signal heard a little short, and its `signals`
always names which. A plugin that tells of signals should go by `signals`, not take only `pattern` `long`. A beep that is
no signal is still only in the call's JSON.

### Interfaces and apps

**The config's voice decoder is each system's own, and `fixed` is gone** ([`recording`](../configuration/recording.md)): the `config`
message has `recording.vocoder` as `standard`, `radio`, `enhanced` or `mbelib`, for P25 Phase 1 and ProVoice as before; a
system's own `recording` can have one too. New beside it: `ambeVocoder`, the same for P25 Phase 2, DMR and NXDN, and `quietDb`, 0 to 40.
An interface that edits `vocoder` should offer the four, and both.
`fixed` sent to the recorder for `recording.vocoder` is still taken, and comes back as the default, `radio`.

## Recorder 0.8.6 (SDK 0.27.0)

### Plugins

**A P25 voice frame says how many before it never arrived**: `lost`, in the `voice` topic's frames, a call's frames
file and the `voice.frames` and `voice.errors` taps' notes ([`voice`](plugins/events.md#voice)). Nothing to change. Absent isn't 0: it
means the recorder doesn't know. Code that builds a `VoiceFrame` or a tap's `FrameErrors` itself, in a test say, needs `lost: None`.

**A call's frames file has each frame as it was received**: `air`, its bits before error correction, how sure the receiver
was of each, and the errors in each codeword ([the frames file](plugins/events.md#a-calls-vocoder-frames)). Nothing to change, but the file is about
three times as big. The `voice` topic doesn't have it. Code that builds a `VoiceFrame` itself needs `air: None`.

**A call's record says what made its audio**: `vocoder` ([call JSON](../guides/recordings.md)). In the SDK it's `CallRecord::vocoder`.

### Interfaces and apps

**A P25 voice frame says how many before it never arrived**: `lost`, in the `voice` message's frames
([Vocoder frames](../api/README.md#vocoder-frames)). Nothing to change, unless you check messages against the schema:
0.8.6's own `protocol.ts` and `/api/schema` leave it out, so take a later one, or allow for it. Absent isn't 0: it means the recorder doesn't know.

## Recorder 0.8.5 (SDK 0.26.2)

### Plugins

**`hello.host.recorder` says what this recorder is called** (`Setup::host.recorder`): the name its user gave it in
Setup, else its computer's. Nothing to change. A plugin that names the recorder to a service can use it, and should
cope with it empty (an older recorder, or `trunk-pro plugin run`). Code that builds a `HostInfo` itself, in a test
say, needs `recorder: String::new()`, or `..Default::default()`.

## Recorder 0.8.4 (SDK 0.26.1)

### Plugins

**0.26.1 fixes two faults in the SDK: rebuild on it if you use `CallQueue`, `Attempt::from_status` or
`http::parse_retry_after`.** Nothing to change in the code, and the plugin API is the same.

- `CallQueue::shutdown` returns within its grace period even while an upload is still going, with every call saved
  (before, it waited for the upload, and a plugin ended meanwhile lost its queue). The upload's call is among those
  saved, and leaves the file if the upload ends well before the process does. So a call is sent at least once, and twice only when
  the process ends between the service taking it and the plugin hearing so. Your upload function may still be running
  when `shutdown` returns: don't take away what it uses there.
- A `Retry-After` too big for a `Duration` (`1e30`) no longer panics the upload's thread. `parse_retry_after` gives a day at most.

**A digital call's vocoder frames can come with it, as a file**: `"frames"` in `audio_formats`
(`format::FRAMES`) adds `files.frames` to `call.concluded` (SDK 0.26.0)
([A call's vocoder frames](plugins/events.md#a-calls-vocoder-frames)). Nothing to change. Code that builds a `CallFiles`
itself, in a test say, needs `frames: None`, or `..Default::default()`.

## Recorder 0.8.3

### Interfaces and apps

**`listen`'s filters name a system by its `id`, not its short name.** `{ "system": "dcfd", "talkgroup": 101 }` becomes
`{ "system": 3, "talkgroup": 101 }` (the system's `id` in the config, the same across renames), as `setSystemEnabled` takes it. A short
name there is answered with an `error`, and what the connection hears stays as it was.

- `status` has `systemIds` beside `systemNames`: each system's `id`, by the number its calls and live audio carry. (An
  audio frame still carries that number, not the id.) `status.systems[]` and the config's systems have their `id` too.
- With client.js: `rec.listen({ system, talkgroup })` and `rec.listen({ filters })` take the id, and so does
  `listenWants(filters, systemId, tg)`. `systemId(status, chunk.system)` is a chunk's system's id.

**A share with the directory that failed says when it's tried again** (nothing to change). `status.systems[].share` has
`retryS`, Unix s, null while it's being tried, and the new command `shareNow` (`{ "system": 3 }`, client.js
`rec.shareNow(id)`) tries it at once.

## SDK 0.25.0 and recorder 0.8.2

### Plugins

**A call's `files.m4a` may be cleaned of noise while its `files.wav` isn't**, on an analog call with
`denoiseDb` set (its system's recording, or its conventional channel's). They are as long as each other, so positions in the call's JSON fit both. Nothing to change; take the
WAV (`"wav"` in `audio_formats`) if yours needs the audio as it was received.

**`status` problems have a new kind, `What::UpdateFailing { service, error }`** (`service`: `Service::RadioReference` or
`Service::Directory`), at `Level::Info`: a system's update in the background keeps failing. A plugin built with an earlier SDK reads
it as `What::Other`. Nothing to change, unless yours matches every `What` with no `_` arm.

**`filter::range` reads a range** (`"1099 - 1000"` is `Some((1000, 1099))`; what isn't one is `None`): how `talkgroup_matches` and
`check_talkgroup` read theirs. Nothing to change. Use it where yours reads a range of its own.

### Interfaces and apps

**The `quit` message is gone: a connection's close code says why it closed.** Every close by the recorder has a code
and a reason.

| Code | Reason | What to do |
|---|---|---|
| `4000` | `quit` | The recorder is exiting. Where you handled `{"type": "quit"}`, handle this. Try again, slowly |
| `4001` | `behind` | You missed messages: reconnect, you're greeted afresh |
| `4002` | `access` | What you may do changed, or your sign-in expired: reconnect |
| `4003` | `refused` | Your access went as you connected: sign in |
| `4004` | `unserved` | Your interface isn't served on that port any more |

- With client.js: `rec.on("quit", …)` no longer fires. Use `rec.on("closed", (why) => …)`, where `why` is `"quit"`, the
  other reasons, or `"lost"` (any other code). `rec.exited` is set as before.
- A connection refused for not being signed in is still answered 401 before it opens, so it has no code
  ([why a connection closed](../api/README.md#why-a-connection-closed)).
- The `quit` command, which stops the recorder, is as it was.

**A new kind of problem: `updateFailing`.** `{ "kind": "updateFailing", "service": "radioReference" | "directory",
"error": "…" }`, about a system: what the recorder does for it in the background with that service (its daily update from
RadioReference, its share with the directory) has failed 3 times in a row or more. It comes and goes as every problem does
(`stats` and `host` `problems`, `GET /api/v1/problems`, `problem` / `problemGone` events).

- Its level is always `info`: list it, but don't turn a light or count a warning for it, as for `gainLow`.
- One system can have both services' at once: tell two apart by `service` too, not by `about` and `kind` alone.
- Control access only: a listen-only connection isn't sent it.

**New messages and fields (optional).** Nothing has to change for them.

- `sources[].downS` in `status`: since when a source is down (it failed, and has sent nothing since), Unix seconds;
  `retryS`: when it's opened again. A source on the network waits longer each time, up to 30 s.
- RadioReference, with control access only: `radioReference` (the sign-in and each system's last update), on
  connecting and when it changes; and the commands `radioReferenceSignIn`, `radioReferenceSignOut`,
  `radioReferenceFind`, `radioReferenceUpdate`, `radioReferencePreview`, `radioReferenceChannels` and
  `radioReferenceSystem`, answered by `radioReferenceDone`, `radioReferenceFound`, `radioReferencePreview` and
  `radioReferenceSystem` with the `id` you sent. `system` in them is a system's `id`, and so are the keys of the status' `updates`. In the config: a system's `radioReference`, a site's
  `nameOrigin`. A preview's `sites` are `{ site, was, name }`, `site` the site's `id`.

**A site's name says where it came from.** New config fields, both optional: a site's `nameOrigin` and a `siteNames`
row's `origin`, each `{ kind, name, at }` as a talkgroup's `origin` is. An app that renames a site sets it to
`{ "kind": "edited", "at": <now, Unix seconds> }`, or takes it out: left as it was, the next update from that source may
replace the name.

**client.js: the address is `socketUrl(host, { secure, token, deflate })` (optional).** For a `Connection` of your own, in place
of putting `/api/ws?deflate=1` together. `rec.unitName` now names radios exactly as the recorder does: spaces around a
row's unit don't matter, and a regular expression the recorder refuses (a lookahead, a back reference) names nothing.

**`found` lists less of your own, in whole Hz.** Nothing has to change. An ordinary scan no longer lists a voice or
conventional channel the config has, or one its systems granted or announced (control channels still are). `freqHz` is
always whole Hz, an air-band channel's too (`118008333`), so it is the key its codes have in `heard`. A frequency heard
as another kind of system counts as news: its `dry` starts over.

**Recording rules have `denoiseDb`** (a whole number, 0–30; 0: off), the top level's and each system's. **A
conventional channel has one too**, over its system's (0: off on it; absent: the system's). An app that writes them
keeps them. An exported channel CSV has one more column, `Denoise dB`, last (before `Stereo`).

**Text messages can be compressed (optional).** Nothing is required: without asking, everything is sent as before.

- Connect to `/api/ws?deflate=1`. Text messages over 1 KB, the greeting's included, then arrive as **binary** frames:
  one byte, `4`, then the JSON as raw deflate. Read the first byte of every binary frame: `2` and `3` are live audio.
- An older recorder ignores the option and sends text, so ask it of any recorder and handle both. One that has it
  lists `deflateText` in `hello.capabilities`.
- client.js does it for you: `TrunkClient` asks when the recorder is on another computer, and `Inbox` keeps the
  messages in order while compressed ones inflate. Its `FRAME` names the frame types.

**`found` lists every signal scans have found (optional).** A new message, on connecting and when it changes: the
survey's signals, kept after the scan and between runs. `survey.candidates` is as it was, for the scan under way.

- To show signals after a scan ends, use `found.signals`; `foundIgnore` dismisses one. Whether a signal is set up
  already isn't in it: compare its `freqHz` with the config.
- The codes of a found conventional channel are in `heard`, which can now have frequencies no row is on.

**Signals are found while recording too, and may be analog (optional).** With `findSignals` in the config (off by
default), `found` also grows while recording, with no scan.

- A signal's `kind` can be `fm` or `am`, in `found` and in `survey.candidates`. FM's `tone` is its CTCSS tone or DCS code.
- `found.signals[].dry` counts the listens running that told nothing new. Nothing needs it.
- A signal can leave the list: a system set up turned out to use its frequency.

**A scan can be kept going (optional).** `surveyStart` takes `repeat: true`: it scans until `surveyStop`.

- Its signals go on `found` only: `survey.candidates` stays empty, and `stage` stays `scanning`.
- `survey.progress.pass` says which pass it is on, from 1. It is null for a scan that goes over the bands once.

**`rfDetail.profile` isn't always 64 long.** The noise floor of a radio sampling under 1.92 MS/s comes in fewer slices
(32 at 1.024 MS/s), still equal and across the whole band. Draw it by its length, not by 64.

**A plugin's copies say what they need, and whether they take settings as they run (optional).** In
`pluginRuntime.runtime.copies[]` (and `plugins`):

- `needs`: the required settings left empty, each `{ key, title, perSystem, systems }`. One that isn't `perSystem` keeps
  the copy from starting. `perSystem` ones are what each of `systems` (ids) still needs; the copy runs without. If you
  worked this out from the plugin's schemas, read it here instead.
- `live`: a change to the copy's own settings reaches it as it runs. False: it restarts for it.
- Every copy in the config is listed, off or on, before anything is recorded too. Before, none were until plugins started.
- `runtime.needs` is now of the copies that are **on**: a plugin isn't said to need setup for a copy that's off.

**An interface says why it doesn't fit (optional).** `interfaces[].apiWhy`, beside `apiFit`, in words; null when it fits.

## SDK 0.24.0 and the recorder released with it

### Plugins (Rust SDK)

**`Plugin::call_concluded` returns a `Report`.** It used to return nothing, so a plugin that forgot to send a
`call.result` built fine and held each call's files for an hour.

| Before | Now |
|---|---|
| `fn call_concluded(&mut self, call: ConcludedCall) { self.queue.push(call); }` | `fn call_concluded(&mut self, call: ConcludedCall) -> Report { self.queue.push(call) }` |
| `self.host.call_result(&call.path, Outcome::Skipped, "talkgroup filtered", "");` then return | `return Report::skipped("talkgroup filtered");` |
| `self.host.call_result(&call.path, Outcome::Ok, "", url);` | `Report::ok().at(url)` |
| reported later from your own thread | `Report::Later`, and `host.call_result` when it's done, as before |

`CallQueue::push` returns `Report::Later`. A call it refuses (the queue full, or stopping) it reports, as before.

**A plugin can be set up more than once: copies.** Each copy is a process of its own, with its own
settings, systems and data folder (#434). Nothing to change for most plugins; but:

- **Don't let a system override your server**, or what goes with it (a key for the whole service):
  take it out of `system_overrides`. Another server is another copy. A plugin that kept a client or a
  `CallQueue` lane per server can keep one (`CallQueue::start`). The recorder's upgrade of an older
  config splits systems that overrode the official plugins' servers into copies; a third-party
  plugin's users get a warning in its log for each override it no longer offers, and **Remove** on its card.
- `hello.copy` / `Setup::copy` (`CopyInfo { number, name, label }`) says which copy a process is. Use it
  only where copies meet outside the recorder (an MQTT client id: two copies mustn't share one).

### Interfaces and apps

- **The config's plugins are copies** (`configVersion` 1). Before, `plugins.<id>` was
  `{ enabled, settings, path, shareDecrypted, systemsOff, sitesOff }` and a system's `plugins.<id>` its
  settings, or a list for several copies. Now:

  | Before | Now |
  |---|---|
  | `plugins.<id>.enabled`, `.settings`, `.shareDecrypted`, `.systemsOff`, `.sitesOff` | the same keys on each of `plugins.<id>.copies[]`, with its `id` (a number, the copy's for good) and `name` (needed with 2+ copies) |
  | (none) | `plugins.<id>.nextCopyId`: the number a new copy gets (then raise it) |
  | `systems[].plugins.<id>`: `{…}`, or `[{…}, {…}]` | `systems[].plugins.<id>`: `{ "1": {…}, "2": {…} }`, by copy number |
  | (none) | `configVersion`: send it back as it came. The recorder refuses a newer one (`configSaved.error`) |

  A plugin is on when any copy is. Copy N after the first goes by `<id>#N` (delay rules, notes), as
  before, but N is now the copy's number, not its place. `pluginRuntime` has `copies`
  (`[{ copy, state, message }]`), and its `message` and notices start with the copy's name when there
  are several. `pluginAction`'s `plugin` is the copy's label. Removing a copy: take it out of
  `copies` (the recorder drops what names it from the systems and delay rules on save).
- **`listen` takes `filters` in place of `system` and `talkgroup`, and live audio can be asked for as Opus.**
  `{ "type": "listen", "on": true, "system": "dcfd", "talkgroup": 101 }` is now
  `{ "type": "listen", "on": true, "filters": [{ "system": "dcfd", "talkgroup": 101 }] }`; every call is `"filters": []`
  (or none). `system` and `talkgroup` of their own are ignored, so a client that still sends them hears every call.
  A call is heard when any filter matches it. `listen` without `codec` is sent PCM (binary type `2`) as before. To save bandwidth (a phone on a cellular link): when `hello.capabilities` has `audioOpus` and
  the client can decode Opus, send `"codec": "opus"`; the audio then comes as type `3` frames (`[3][u16 system][u32 call]
  [u32 talkgroup][u16 n]`, then `n` × `[u16 length][Opus packet of 20 ms, 8 kHz mono]`), and any call the recorder
  doesn't encode still comes as type `2`: handle both for every call, in the order they come.
  client.js does all of this (`rec.listen({ filters })`, `AudioReceiver`); `rec.listen({ system, talkgroup })` still
  works, as one filter.
  See [Opus, to save bandwidth](../api/README.md#opus-to-save-bandwidth).
- A plugin's `pluginRuntime` has `unreported`: calls it was given and never reported on within the hour. It's
  counted apart from `ok`, `skipped`, `declined` and `failed`, which are what the plugin said. Each of its
  `minutes` has a fifth count, `unreported`.
- The problem kind `callsUnreported` (`calls`: in the last hour) is about a plugin.

## SDK 0.23.0 and the recorder released with it

One rule runs through all of it: **things are named by id, not by their place in a list or their name.** A system's
`id`, a site's `siteId` and a source's `id` are the config's own and stay the same when the thing is renamed or
moved; `hello` lists them (`systems[].id`, `sites[].id`, `sources[].id`).

### Interfaces and apps (the WebSocket and HTTP API)

**1. A trouble's events are `problem` and `problemGone`** (`monitorEvent`).

The recorder judges what's wrong into the [problems list](../api/README.md#problems) (`stats.problems` while
recording, `host.problems` for the computer and the plugins, `GET /api/v1/problems` for all of it). The event feed
now says each problem's start and end, and nothing else about troubles: the kinds below are gone.

| Old `kind` | Now `problem.about` | `problem.what.kind` (figures) |
|---|---|---|
| `controlLost` / `controlRegained` | `{ "of": "site", "id": … }` | `controlLost` (`hz`: the control channel, or `null`) |
| `sourceDrops` | `{ "of": "source", "id": … }` | `dropping` (`perS`) |
| `sourceClipping` | source | `clipping` (`pct`) or `fullScale` (`peakDb`) |
| `sourceQuiet` | source | `gainLow` (`peakDb`) |
| `sourceRecovered` | source | the `problemGone` of whichever ended |
| `pluginHealth` | `{ "of": "plugin", "id": "<copy label>" }` (the plugin's id for its first copy, `id#N` for copy N: one problem per copy) | `pluginState` (`message`); also `serviceDown`, `pluginProblem`, `callsFailing` |
| `linkDown` / `linkUp` | `{ "of": "computer" }` | `hostsDown` (`upPct`, `down`: the hosts not answering) |
| `diskLow` | `{ "of": "disk", "id": "recordings" \| "data" }` | `diskFull` (`usedPct`) |
| `folderUnwritable` / `folderWritable` | `{ "of": "folder", "id": "recordings" \| "spool" }` | `unwritable` (`why`, `lost`) |
| `spoolLow` / `spoolRecovered` | `{ "of": "disk", "id": "spool" }` | `spoolFilling` (`usedPct`) |
| `spoolRemoved` | disk `spool` | `spoolRemoved` (`times`) or `spoolGone` |
| `clockOff` / `clockOk` | `{ "of": "clock" }` | `clockOff` (`why`) |

Before:

```json
{ "type": "monitorEvent", "t": 1765540000.0, "level": "bad", "kind": "controlLost",
  "system": "dcfd", "site": "Downtown", "freqHz": 851012500 }
```

Now:

```json
{ "type": "monitorEvent", "t": 1765540010.0, "level": "error", "kind": "problem",
  "problem": { "about": { "of": "site", "id": 2 }, "level": "error",
               "what": { "kind": "controlLost", "hz": 851012500 }, "since": 1765540000.0 },
  "system": "dcfd", "site": "Downtown", "episode": 41, "sinceS": 1765540000.0 }
```

What to do:

- Read `problem` and `problemGone` in place of the old kinds. Say the trouble from `problem.what` (its `kind` and
  figures; [the tables](../api/README.md#problems) list every one), and find what it's about by `problem.about`'s id.
  The names beside it (`system`, `site`, a source's `title` and `device`) are what the thing was called when the
  event was made, for showing an old event after a rename; a source's `source` field is gone (`problem.about.id`).
- `level` is a problem's on every event: `info`, `warning`, `error`. `ok`, `warn` and `bad` are gone; an end is
  `problemGone`, not a level.
- A problem is an event once it has lasted 10 s, and again if it gets more serious; its end is sent only if its
  start was. So a blip shorter than 10 s is in the list (the lights) and not in the feed.
- An episode is one thing (`about`) with one `what.kind`. `episode`, `sinceS`, `times` and `ends` are as before;
  key your own grouping by `about` + `what.kind` if you don't use `episode`.
- **"Going on" is the problems list**, not the feed: a problem is going on while it is in `stats.problems` or
  `host.problems`. Don't infer it from a start with no end.
- New kinds you may now see: `noCodec` (about a system: a TETRA system whose codec isn't set up) and
  `decoderStopped` (about a site or a system: a part left off after three panics, `hz` the frequencies).
- A folder's path is no longer in any event: `host.platform.folders` has it (control access only).
- Unchanged: `tgFirstSeen`, `unitFirstSeen`, `tonePattern`, `clockStep`, `spoolFull`, and `alert` but for the next
  item.
- Write the reader so an unknown `kind`, `about.of` or `what.kind` is shown plainly or skipped: more will come.

**2. An `alert` event names its system by id too.** It carries the plugin's alert as sent, `systemId` beside
`system` (the short name, absent when the alert names no system or one the recorder doesn't have).

**3. `setSystemEnabled` takes the system's id.** `{ "type": "setSystemEnabled", "system": "dcfd", … }` becomes
`"system": 3` (the system's `id`), as `releaseRadio` takes a source's id.

**4. `status` carries ids and series keys.** Each of `systems[]` has `id` and `key`, each of its `sites[]` has
`siteId` and `key`. Match the status to the config by id, not by name, and read a series by the `key` sent
(`sys/…`, `…/site/…`) instead of building the key from names: a site renamed while recording keeps its figures.

**5. A saved call's copies name their radio by the source's id.** `copies[].source` (a place in Setup's list) is
`copies[].source_id` (absent when not known). Find the radio among the config's sources by `id`.

**6. One call by its path.** `callsQuery` and `GET /api/v1/calls` take `path` (the call filed there alone). A
`tones` row has `callPath`, the call the pattern was last heard on: fetch that to play it.

**7. What View access is no longer sent.** `radios` (the radios found, SoapyRemote servers' addresses among them)
goes to control access only, as do a plugin's problem events; View isn't sent `host.platform.tetraCodec` or any
folder's path.

**8. A neighbouring site is `{ identity, freqHz }`.** In `status` and the survey monitor, each of `adjacent[]`
was P25-shaped (`wacn`, `sysId`, `rfss`, `site`, `freqHz`, whatever the system's kind). It is now

```json
{ "identity": { "mcc": 310, "network": 42, "site": 402 }, "freqHz": 422512500 }
```

with `identity` a `SiteIdentity` holding the fields of the announcing system's kind (P25 `wacn`, `sysId`, `rfss`,
`site`; NXDN `sysId`, `site`; LTR `site`; TETRA `mcc`, `network`, `site`). Read `adjacent[].identity.*`. A
`SiteIdentity` (a site's own too) may now carry `mcc`. The survey monitor says its `kind` (`p25`, `smartnet`).

**9. A survey candidate has `label`**, the recorder's name for its kind ("P25 (voice / data)", "DMR (conventional /
data)"): show it in place of a table of your own. The log's "Recording Analog" is now "Recording FM" or
"Recording AM", if you match on log text.

**10. A plugin delay's talkgroups are picked as `recordTalkgroups` is.** In the config (`pluginDelays`, the
recorder's and each system's), a rule's `talkgroups` list and `exceptTalkgroups` are one object, `talkgroups`:
`{ "talkgroupMode": "only", "talkgroupAllow": [...], "talkgroupDeny": [...] }` (`all`, `only`, `allBut`; protocol.ts
`TalkgroupPick`). `"talkgroups": ["1001"]` becomes `{ "talkgroupMode": "only", "talkgroupAllow": ["1001"] }`, and
`"exceptTalkgroups": ["1001"]` alone becomes `{ "talkgroupMode": "allBut", "talkgroupDeny": ["1001"] }`. An app that
shows or edits delays reads and writes that shape; `setConfig` refuses one whose lists aren't talkgroups, or
`only` with none listed. A config file with the old lists doesn't load: re-enter those delays.

**11. New call fates.** A call's `reason` (and the series `calls/why/<reason>`) may be `decoderFailed`: its
channel's decoding panicked as it opened, or that frequency is left off after its panics (also a `decoderStopped`
problem about the system, `hz` now naming trunked voice channels too). A call's `end_reason` may be `moved` (the site
moved it to a channel it couldn't follow; it was `reassigned`) or `decoderFailed` (its decoding panicked and was
made afresh; it was `stopped`, the same as pressing Stop). `callFates()` labels them; treat an unknown one as
plain text.

**12. A SoapyRemote source's series key is its server's address in lower case, with its port.** `status`'s and
`hello`'s `key` and `statsQuery`'s series for a source on `driver=remote,remote=…` read `src/soapy-<host>:<port>`
the way the found servers list does: the host in lower case, `55132` when the config leaves the port off, no
login. One whose config spelled it `tcp://RadioPi.local/` was `src/soapy-RadioPi.local_`; ask for the new key
(`hello` says it) rather than building it.

**13. A capture's `trp:source` and the diagnostics' `radios[]` carry every setting of the source's kind.** They
were a hand list of keys; now they are the source as the config writes it with what names the radio taken out
(serial, index, address, device arguments, SoapySDR device settings, file path, stream URL, name). New: `id`,
`centerHz`, and the settings the list had missed (a bladeRF's bandwidth, an RFOne's input, a SpyServer's format
and gain). A reader that listed the keys it expects should take any it finds.

**14. The radios found are one list, one record per radio, in one `radios` message.** The `devices` message (RTL-SDR
dongles) and command are gone, and so are `radios`' per-driver `devices` arrays and its `network` entry: every
radio found, of any kind, is a `FoundRadio` in `radios.radios`, and the drivers' state is `radios.drivers`. Both go
to control access only. `{ "type": "devices" }` becomes `{ "type": "listRadios" }` (quick: no USRP or SoapySDR
search, nothing on the network asked); `findRadios` stays (those too, a few seconds). Both are answered with
`radios`.

Before:

```json
{ "type": "devices", "devices": [ { "index": 0, "serial": "00000001", "product": "RTL2838UHIDIR",
    "busy": "in use by another program", "bus": "1" } ] }
{ "type": "radios", "radios": {
    "airspy": { "available": true, "detail": "built in",
                "devices": [ { "serial": "735863dc2f650ae3", "label": "Airspy R2 · SN 735863DC2F650AE3",
                               "model": "R2", "rates": [10000000, 2500000] } ] },
    "usrp": { "available": true, "detail": "UHD 4.6.0", "devices": null },
    "network": { "available": true, "detail": "built in",
                 "devices": [ { "kind": "spyserver", "address": "pi:5555", "label": "Airspy R2 / Mini at pi:5555",
                                "model": "Airspy R2 / Mini", "rates": [2500000, 1250000], "gains": [0, 1, 2] } ] },
    … } }
```

Now:

```json
{ "type": "radios",
  "radios": [
    { "kind": "rtlsdr", "by": "serial", "id": "00000001", "label": "RTL2838UHIDIR · SN 00000001", "bus": "1" },
    { "kind": "rtlsdr", "by": "serial", "id": "00000002", "label": "RTL2838UHIDIR · SN 00000002", "bus": "1",
      "openBy": 2 },
    { "kind": "airspy", "by": "serial", "id": "735863dc2f650ae3", "label": "Airspy R2 · SN 735863DC2F650AE3",
      "caps": { "model": "R2", "rates": [10000000, 2500000] },
      "taken": { "at": 1765540000, "why": "Airspy 735863dc2f650ae3 is in use by another program" } },
    { "kind": "usrp", "by": "args", "id": "serial=31AB2C4", "label": "B200 · SN 31AB2C4" },
    { "kind": "soapy", "by": "args", "id": "driver=airspy,serial=a7", "label": "AirSpy One [a7]", "driver": "airspy" },
    { "kind": "spyserver", "by": "address", "id": "pi:5555", "label": "Airspy R2 / Mini at pi:5555",
      "caps": { "model": "Airspy R2 / Mini", "rates": [2500000, 1250000], "gains": [0, 1, 2] } }
  ],
  "drivers": {
    "usrp": { "available": true, "detail": "UHD 4.6.0", "searched": true },
    "hackrf": { "available": true, "detail": "built in", "searched": false },
    "airspy": { "available": true, "detail": "built in", "searched": false },
    "hydrasdr": { "available": true, "detail": "built in", "searched": false },
    "bladerf": { "available": false, "detail": "libbladeRF isn't installed", "searched": false },
    "soapy": { "available": true, "detail": "SoapySDR 0.8.1", "searched": true,
               "modules": [], "searchPaths": [], "servers": [] } } }
```

What to do:

- Read the list, not the drivers: `kind` is a source's `type`, and `by` + `id` are what a source names it by
  (`serial`: its `serial`; `args`: a USRP's or SoapySDR device's `args`; `address`: an `rtl_tcp` server's or a
  SpyServer's `address`). An RTL-SDR's index is its place among the RTL-SDRs (`by` not `address`) in the list; the
  `index` and `product` fields are gone (`label` says the product and serial). What a radio said it is (`model`,
  `rates`, `rateRange`, `oversampleRange`, `gains`) is under `caps`.
- **`taken` is a past observation with a time, not a state.** It means: the last time this recorder tried to open
  the radio, another program had it (`at`, Unix seconds; `why`, the driver's words). It is never set from listing
  (an RTL-SDR's old `busy` was a USB claim made while listing, which could be wrong both ways), it's cleared when
  the radio is tried again, opens, or is no longer found, and it may no longer hold. Say it with its age ("in use by
  another program, as of 5 m ago"); don't grey the radio out or refuse it for it. Drivers that can't tell "in use"
  from another failure (USRP, SoapySDR, `rtl_tcp`) never set it.
- **`openBy`** is separate: the `id` of the source of this recorder's that has the radio open now, for as long as
  it does. Use it for "open in Source 2", and to leave the radio out of spares.
- `drivers` is `null` in the browser build (WebUSB dongles only). `searched` says whether a USRP's or SoapySDR's
  radios were looked for (they wait for `findRadios`); the old `devices: null` meant that.
- **Trunk Monitor:** drop its `devices` handling and the per-driver `devices`/`network` reading of `radios`; read
  `radios.radios` as above, send `listRadios` where it sent `devices`, show `taken` as "in use by another program,
  as of <age>" from `taken.at` (not as a current busy flag), and show `openBy` by the source's title. A View
  connection gets no `radios` at all.

**15. `state` says which storage settings wait for the app's next start.** New: `appRestart`, the keys under
`storage` saved since Trunk Recorder Pro started that its store reads only then (`backend`, `url`, `lowWrite`,
`radioIndex`, `talkgroupIndex`, `commitSeconds`, `retentionDays`, `statsDays`); left out when none. It is apart
from `restartNeeded` (the next recording Start): only starting the app again takes these. `GET /api/v1/storage`'s
`retentionDays` and `commitSeconds` are now the ones the store opened with, not the config's. An app that edits
storage settings can show `appRestart`; one that doesn't can ignore it.

### Plugins (`trunk-recorder-plugin` 0.23.0)

Rebuild on 0.23.0. A plugin built on 0.22 keeps running against the new recorder with these gaps: every copy's
`source` reads 0, the new problem kinds read as `Other`, and an alert it sends loses its `short_name`,
`transmission_id` and `call_id` (title, text, rule, talkgroup, unit and path still arrive).

| What | 0.22 | 0.23.0 | What to do |
|---|---|---|---|
| A copy's radio | `CallCopy.source: usize` (place in the list) | `CallCopy.source_id: u32` (0: not known) | Find the radio among `hello`'s `sources` by `id` |
| An alert's system | `Alert.short_name: String` | `Alert.system_id: u32` (0: none) | Send the `system_id` the event you're alerting on carried |
| An alert on the wire | snake_case | camelCase (`systemId`, `transmissionId`, `callId`) | Nothing in Rust; other languages rename the fields ([`alert`](plugins/protocol.md#alert)) |
| `What::ControlLost` | unit | `ControlLost { hz: Option<f64> }` | Match with `{ .. }` |
| `What::HostsDown` | `up_pct` | also `down: Vec<String>` | Match with `{ .. }` |
| New `What` kinds | | `NoCodec`, `DecoderStopped { hz }` | Add arms, or leave them to your `_` / `Other` arm |
| `Problem.level` | failed the message on an unknown level | an unknown level reads as `info` | Nothing |
| `SystemStatus.decode_rate` | messages decoded a second | messages a second on the air, 0 once the radio has sent nothing for 10 s | A plugin that reports "control channel lost" from it now sees a stopped radio |
| `status.problems` | every problem to every plugin not off for it | one about a system or site the run doesn't have goes to no one | Nothing |
| `SiteIdentity` | | gains `mcc: Option<u16>` (TETRA) | A struct literal needs `mcc` or `..Default::default()` |
| `VoiceMode` | | `label()`: its name as the call log says it | Use it in place of a table of your own |
| `calls.query` | | takes `path`: that one call | Use it to fetch the call an alert or a `call.concluded` names |
| A tone pattern's kind | `TonePattern.pattern: String` | `TonePattern.pattern: PatternKind` (`two_tone`… as before on the wire; a newer kind reads as `Other`) | Match `PatternKind::TwoTone` etc. instead of the string |
| Call fates | | `NotRecorded::DecoderFailed`; `CallEnd::Moved` (was `Reassigned`), `CallEnd::DecoderFailed` (was `Stopped`) | Add arms to an exhaustive `match`; a 0.22 plugin reads them as none |
| What became of a copy | kept unless `CopyFate::Duplicate`, by hand | `CopyFate::kept()`; `fates().copy` is `Vec<CopyFateInfo>` (`info`: key and label, `kept`) | Ask `fate.kept()` in place of comparing with `Duplicate` |

Plugins are not sent the event feed: a plugin reads troubles from `status.problems`
([Plugin events](plugins/events.md#status)), which was and is the whole list each time. Nothing there changed
shape but the `What` kinds above.
