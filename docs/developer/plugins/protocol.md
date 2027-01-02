# Plugin protocol

The wire protocol between the recorder and a plugin, message by message, for writing a plugin in a
language other than Rust. The Rust SDK implements all of it, and its
[`protocol`](https://docs.rs/trunk-recorder-plugin/latest/trunk_recorder_plugin/protocol/index.html)
module (`crates/trunk-recorder-plugin/src/protocol.rs`) is the reference. How a plugin runs, and
why, is in [Writing plugins](../../plugins/writing-plugins.md#how-a-plugin-runs); the events are
in [Plugin events](events.md).

This is plugin API version **2** (`API_VERSION`). Version 2 (SDK 0.24.0) is when plugins became
copies, each with its own settings: a plugin built for it refuses an older recorder, and an older
recorder won't install or start it. The recorder still runs plugins built for 1.

## Transport

- The recorder runs the plugin's executable **with no arguments**, with the plugin's data folder
  as its working directory (and, on Linux and macOS, in a process group of its own).
- The recorder writes to the plugin's **stdin** and reads its **stdout**. Each message is one JSON
  object on one line, UTF-8, ending in `\n`, with a `type`.
- The plugin's **stderr** is read line by line into its log, and so is a line on stdout that isn't
  a protocol message.
- **Both sides ignore** message types and fields they don't know. New fields and types can appear
  within an API version; removing or changing one needs a new version.
- **A set of names can grow too.** A later recorder may name a system kind, a reason, a voice
  mode, a frame kind, a tap's data or a page format that yours has no name for. Read the rest of
  the message: treat the name as "other" (an optional one as absent, a log level as `info`). The
  SDK does this: each such type has an `Other`, and an optional name it doesn't know is `None`.
  A message it still can't read (a vocoder it doesn't have, say) it passes over, warning once
  for that type of message, and carries on with the next.

## `--describe`

Run with the single argument `--describe`, a plugin prints its manifest as one JSON object on
stdout and exits 0. It has 10 seconds; one that runs out is asked again, for 30.

```json
{
  "id": "openmhz",
  "name": "OpenMHz",
  "version": "1.0.0",
  "description": "Uploads calls to OpenMHz.",
  "api": 2,
  "subscribe": ["call.concluded"],
  "audio_formats": ["m4a"],
  "config": { "type": "object", "properties": { … }, "x-order": [ … ] },
  "system_config": { "type": "object", "properties": { … }, "x-order": [ … ] },
  "system_overrides": ["server"],
  "site_overrides": ["apiKey"],
  "repository": "https://github.com/TrunkRecorder/trunk-plugin-openmhz",
  "authors": ["…"],
  "license": "GPL-3.0-or-later"
}
```

| Field | Required | |
|---|---|---|
| `id` | yes | `[a-z0-9][a-z0-9-]*`. The registry key and the install folder |
| `name`, `version`, `description` | yes | The display name, the plugin's semver, one sentence for the plugin store |
| `api` | yes | The plugin API version it speaks. The recorder refuses a manifest with none, or a higher one than it knows |
| `subscribe` | yes | Topics: `call.start`, `call.update`, `call.end`, `call.concluded`, `unit`, `audio`, `voice`, `status`, `totals`, `tone_pattern`, `log` ([Plugin events](events.md)) |
| `audio_formats` | no | `["m4a"]` to get M4A with `call.concluded`; add `"wav"` to have the WAV written as well. `"frames"`: a digital call's [vocoder frames](events.md#a-calls-vocoder-frames) too, as a file |
| `config`, `system_config` | no | [Settings schemas](#settings-schemas): the plugin's own settings, and those it takes for each system. Leave them out for none |
| `system_overrides` | no | Top-level keys of `config` a system may set again for itself (another server, say). None: every system has the plugin's settings |
| `site_overrides` | no | Top-level keys of `system_config` a site of a system may set again for itself (an account for that site). None: a system's sites have its settings |
| `homepage`, `repository`, `authors`, `license` | no | |
| `page` | no | `{ "title": "…" }`: a page of its own in the recorder's navigation, for settings too many for its card. An empty title is the plugin's name |
| `contribute` | no | Buttons elsewhere in the interface: `[{ "on": "signal", "label", "hint", "append", "item" }]`. Pressed on one of a system's signals in Setup, it adds `item` to the settings array `append`, with `{system}`, `{signal}` (`system:ID`), `{id}` and `{name}` filled in (a string that is just one placeholder inside an array becomes that value), and opens the plugin's page |
| `live_settings` | no | `true`: it takes new settings as it runs ([`settings`](#settings)) instead of being restarted |

The Rust SDK also answers `--version` with the version alone.

## Recorder → plugin

The first message is always `hello`, once.

### `hello`

```json
{
  "type": "hello",
  "api": 2,
  "host": { "name": "trunk-pro", "version": "0.5.0", "recorder": "Shack" },
  "config": { "server": "https://api.openmhz.com" },
  "systems": [
    { "index": 0, "id": 1, "short_name": "county", "kind": "p25", "name": "County Public Safety",
      "fcc_call_sign": "WPXT459", "fcc_name": "COUNTY OF EXAMPLE",
      "fcc": { "851012500": { "call_sign": "WPXT459", "name": "COUNTY OF EXAMPLE" } },
      "sites": [{ "id": 1, "name": "north" }, { "id": 4, "name": "south", "config": { "apiKey": "…" } }],
      "config": { "apiKey": "…" } },
    { "index": 1, "id": 2, "short_name": "city", "kind": "p25", "sites": [{ "id": 2, "name": "city" }],
      "config": { "apiKey": "…" }, "settings": { "server": "https://openmhz.example.org" } },
    { "index": 2, "id": 3, "short_name": "conv", "kind": "conventional", "config": null }
  ],
  "capture_dir": "/home/me/TrunkRecorderPro",
  "data_dir": "/home/me/.config/trunk-pro/plugin-data/openmhz",
  "audio_formats": ["wav", "m4a"],
  "sources": [
    { "id": 1, "index": 0, "title": "Source 1 (roof)", "name": "RTL-SDR SN 00000001", "driver": "rtlsdr", "auto_tune": true },
    { "id": 3, "index": 1, "title": "Source 2", "name": "Airspy SN 26a8", "driver": "airspy", "auto_tune": false }
  ],
  "copy": { "number": 1, "label": "openmhz" }
}
```

| Field | |
|---|---|
| `api` | The recorder's protocol version |
| `host` | The recorder's `name` and `version`, and what its user calls it (`recorder`: Setup's **Recorder name**, else its computer's name; SDK 0.26.2), for telling a service which recorder this is. Not sent by a recorder before 0.8.5 or by `trunk-pro plugin run` |
| `config` | The settings of this copy of the plugin, as the user entered them; `null` when there are none |
| `systems` | The systems calls can come from, conventional ones included, but not those the user turned the plugin off for: nothing about those is sent |
| `capture_dir` | Where calls are stored. Always a full path, as are the paths of each call's files |
| `data_dir` | The plugin's own folder, kept across restarts and upgrades (queues, state) |
| `audio_formats` | What `call.concluded` will carry this run: always `wav`, plus the formats the plugin asked for that the recorder can make (`m4a`, `frames`) |
| `sources` | The radios it receives with (Setup's Sources), in Setup's order, as recording started: the same as `totals`' `sources`, less the `key` (known once a radio opens). Missing from a recorder before it: none |
| `copy` | Which copy of the plugin this process is: its `number` (1 for the first, the copy's for good), its `name` (left out when it's the only copy and has none) and its `label` (the plugin's id for copy 1, `<id>#<number>` for the others: what the recorder's log, delay rules and data folder call it). The user sets a plugin up more than once to upload to two servers, say: each copy is a process of its own, with its own `config`, `systems` and `data_dir`. Most plugins needn't care; one whose copies meet outside the recorder (an MQTT client id) tells them apart by it. Missing from a recorder before copies: the first |

Each system:

| Field | |
|---|---|
| `index` | The `system` events carry for it, for this run only: from 0, the trunked systems then the conventional ones |
| `id` | Its identity, the same across runs and renames; events carry it as `system_id` |
| `short_name` | Unique among the recorder's systems, and what users know it by; it changes when the system is renamed |
| `kind` | `p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`, `tetra` or `conventional` (the SDK's `SystemKind`) |
| `name` | What people call it. Optional, and often missing |
| `fcc`, `fcc_call_sign`, `fcc_name` | Its FCC licenses by frequency (Hz, as a string: `call_sign`, `name`), and the call sign and licensee that name it. Optional, and often missing |
| `sites` | Trunked systems only, not those the plugin is off for: each site's `id` (permanent, as a system's; events carry it as `site_id`), its `name` (events carry it as `site`), and, when the site sets some of the keys `site_overrides` names, `config`: the system's `config` with those changes |
| `config` | The plugin's settings for this system, or `null` |
| `settings` | When it's there: the plugin's `config` with the changes this system makes to the keys `system_overrides` names. Without it, `config` applies to the system as it is |

Each source:

| Field | |
|---|---|
| `id` | Its identity, the same across edits (a serial, an address, a move in the list) and runs: what names a source by id (a problem about it, `{"of": "source", "id": 3}`) goes by it. The SDK's `Setup::source(id)` finds it |
| `index` | Its place in Setup's list this run, from 0: what `status`'s `source` and `totals`' `sources[].index` go by |
| `title` | As Setup and the recorder's messages name it: `Source 2`, or `Source 2 (roof)` with a name |
| `name` | Which radio it is: `RTL-SDR SN 00000001`, `file x.cu8` |
| `driver` | `airspy`, `hackrf`, `rtlsdr`, … |
| `auto_tune` | AutoTune corrects it |

The plugin answers [`ready`](#ready) when it's running. If it can't run with these settings, it
sends a `status` of `error` saying why, and exits with status **78**.

### Events

`call.concluded`, `call.start`, `call.update`, `call.end`, `unit`, `audio`, `voice`, `status`,
`totals`, `tone_pattern`, `log` and the signal taps (`tap.<id>`, all of `type` `tap`), each only to a plugin that subscribed to it. Their fields are
in [Plugin events](events.md).

### `action`

```json
{ "type": "action", "request": 7, "action": "test", "value": { "name": "Discord", "url": "…" } }
```

Someone pressed one of the plugin's buttons (`x-actions` in its settings schema). `action` is the
button's `id`; `value` is the settings object the button is on (an item of an array, or the whole
settings), as edited, saved or not. Answer with [`action.result`](#actionresult) and the same
`request` within 15 seconds; the answer is shown by the button, in the browser that pressed it.
Only a plugin that has actions is sent one.

### `settings`

The plugin's settings changed while it runs: the `hello` it would start with now, with
`"type": "settings"`. Only a plugin with `live_settings` is sent one; others are restarted. A
plugin that can't take them reports an `error` status and keeps the ones it had.

### `calls`

```json
{ "type": "calls", "request": 3, "entries": [{ "path": "county/2026/9/30/101-1790771550_857587500", "record": { "call_num": 412, "short_name": "county", "talkgroup": 101, … }, "audio": true, "json": true }], "next": "1790771550000:county/2026/9/30/101-1790771550_857587500" }
```

The answer to a [`calls.query`](#callsquery), with its `request`: a page of recorded calls, newest
first (by start, then path).

| Field | |
|---|---|
| `entries` | Each call's `path`, its `record` (the call JSON), and whether its audio (`audio`) and `.json` file (`json`) are still kept |
| `next` | There when more calls remain: send it back as the next query's `cursor`. Opaque |
| `error` | Why the answer is only the recent calls (the recorder's call store is off) |

### `settings.saved`

```json
{ "type": "settings.saved", "request": 4, "ok": false, "message": "saving would restart it: its systems have settings of their own" }
```

The answer to a [`settings.save`](#settingssave), with its `request`: saved (`ok`), or `message`
saying why not. Saved, the new settings came first, as [`settings`](#settings).

### `shutdown`

```json
{ "type": "shutdown", "grace_s": 10 }
```

The recorder is stopping, or restarting the plugin. Finish or save what's in progress, then exit.
The recorder closes stdin after this message, and kills the process if it's still running
`grace_s` seconds later. Treat stdin closing without a `shutdown` the same way.

## Plugin → recorder

### `ready`

```json
{ "type": "ready" }
```

It read `hello` and is running.

### `log`

```json
{ "type": "log", "level": "info", "message": "Uploading calls for county" }
```

`level` is `error`, `warning` (`warn` is read too), `info` or `debug` (the SDK's `Level`, which also has `trace` and `fatal`: the log's own). All but `debug` go to the plugin's log in the
interface and to the recorder's log; `debug` is dropped.

### `status`

```json
{ "type": "status", "state": "warning", "message": "OpenMHz isn't answering; 12 calls waiting" }
```

`state` is `ok`, `warning` or `error` (the recorder itself says `off` and `starting` of a plugin that isn't up). It's shown on the plugin's card until the next status.

### `notice`

```json
{ "type": "notice", "key": "token", "state": "warning", "message": "The API key was refused: check it in its settings" }
```

Something that stays true until the plugin says otherwise (a setting to fix), shown on its card
under the status. A later `status` doesn't hide it, and the plugin's health is the worst of its
status and its notices. A notice with the same `key` replaces it; one with no `state` takes it
away; all go when the plugin stops or restarts. (Since SDK 0.16.0.)

### `alert`

```json
{ "type": "alert", "title": "Emergency", "text": "TG 1541 Prisons PICC", "rule": "Emergencies",
  "systemId": 3, "talkgroup": 1541, "callId": 4182 }
```

Something for the people watching the recorder to know now: an emergency, a talkgroup heard for
the first time, a page a rule matched. The recorder puts it on its event feed (the dashboard's
Lately and Events pages, and every connection's [`monitorEvent`](../../api/README.md) of kind
`alert`, View connections too) and keeps it with the recent events, so an app that connects later
still gets it. It isn't for the plugin's own health (`status`, `notice`), nor for every call. Its
fields are camelCase, as the feed's events are: the feed's `alert` is this message as sent, with
the plugin's id and the system's short name beside it. (Since SDK 0.23.0: `systemId` in place of
`short_name`, and `transmissionId`, `callId` in place of `transmission_id`, `call_id`.)

| Field | |
|---|---|
| `title` | The headline: `Emergency`, a rule's own title |
| `text` | Optional: for a person to read |
| `rule` | Optional: what in the plugin raised it (a rule's name) |
| `systemId`, `talkgroup`, `unit` | Optional: the system (by its id, `hello`'s `systems[].id`, every event's `system_id`), talkgroup and radio it's about. With a system and talkgroup, its row opens that talkgroup. A system the recorder doesn't have is read as none: the alert is still shown |
| `transmissionId`, `path` | Optional: the concluded call it's about, and where it's filed (the `call.concluded`'s `path`): what an app plays |
| `callId` | Optional: instead, the call still running (a `call.start`'s `id`, a tap chunk's `call_id`) |

### `call.result`

```json
{ "type": "call.result", "path": "county/2026/9/30/101-1790771550_857587500", "outcome": "ok", "message": "", "url": "https://openmhz.com/system/county?call=…", "took_ms": 840 }
```

| Field | |
|---|---|
| `path` | The `path` of the `call.concluded` |
| `outcome` | `ok`, `skipped` (not handled, on purpose: not for this plugin), `declined` (the service answered and turned it away, as it means to: it has the call already, or doesn't take that kind) or `failed` (given up on). Skipped and declined are counted apart on the plugin's card, and both count as done |
| `message` | Optional: why it was skipped, declined or failed, in a few words, the same each time (`talkgroup filter`, not `talkgroup 101 filtered out`). The card counts calls by it, so the call's own details (its talkgroup, a file, a server's error text) go in a [`log`](#log) line |
| `url` | Optional: where the call can be found now |
| `took_ms` | Optional: how long the work on the call took (an upload's last try), so the dashboard tells uploading from waiting |

Send one for every `call.concluded`, whatever becomes of the call; one not sent within an hour is
settled as failed and counted as unreported on the plugin's card. See [What becomes of a call](../../plugins/writing-plugins.md#what-becomes-of-a-call).

### `call.product`

Something the plugin made of a call, for the recorder to keep with it and pass on: see
[Products](events.md#products).

```json
{ "type": "call.product", "transmission_id": "county-101-9001644-1790771550123", "time": 1790771560.0,
  "kind": "transcript", "data": { "text": "Engine four responding", "language": "en" } }
{ "type": "call.product", "call_id": 4182, "time": 1790771552.4,
  "kind": "page", "data": { "protocol": "pocsag", "baud": 1200, "address": 1234560, "format": "alpha", "text": "ENGINE 4 RESPOND" } }
```

| Field | |
|---|---|
| `transmission_id` | The call, from the `call.concluded` it came in (`call.transmission_id`). For a call concluded before this run, or more than a couple of thousand calls ago, say where it is filed too: `"call": { "path": … }`, the path its `call.concluded` had (`Product::of_call`) |
| `call_id` | Instead, for a call still running: the `call_id` of the [tap](events.md#tapid) chunk it was decoded from (or a `call.start`'s `id`). The recorder holds the product until the call concludes; if the call isn't saved, its products go with it |
| `time` | Unix seconds; left out, now |
| `kind`, `data` | What it is. One of the kinds in [Products](events.md#products), or one of your own: give its `data` a `text` |

A product that names no call, or a call the recorder doesn't have, is left out (a debug log line
says so). On a system marked [**Data only**](../../configuration/recording.md) a call is kept
only if a product comes for it by 2 s after it ends, so a decoder sends each as it decodes it.

### `metrics`

```json
{ "type": "metrics", "queued": 12, "retrying": 12, "inFlight": 0, "retries": 30, "bytesSent": 5242880, "latencyMs": 640.0,
  "lastOk": 1790771500.0, "lastError": 1790771555.0, "lastErrorText": "HTTP 503",
  "endpoints": [{ "name": "OpenMHz", "state": "down", "lastError": "HTTP 503" }], "extra": { "listeners": 3 } }
```

How the plugin's work is going, for the Plugins page. The field names are camelCase, unlike the
rest of the protocol. Every field is optional; totals are since the plugin started. Send it when
something changes, at most every few seconds.

| Field | |
|---|---|
| `queued` | Calls waiting to be worked on (ready, or waiting to retry) |
| `retrying` | Of those, waiting to retry after a failure |
| `inFlight` | Being worked on now |
| `retries` | Tries that failed and will be retried, in total |
| `bytesSent` | Bytes sent, in total |
| `latencyMs` | How long one piece of work (an upload) takes, smoothed |
| `lastOk`, `lastError`, `lastErrorText` | Unix s of the last success and the last failure, and what the failure was |
| `endpoints` | The services it talks to: each one's `name`, `state` (`unknown`, `up`, `degraded`: answering, with failures, or `down`), and optionally `latencyMs`, `lastOk`, `lastError` |
| `extra` | Anything else worth showing, by name, shown as it is |

### `calls.query`

```json
{ "type": "calls.query", "request": 3, "system": "county", "talkgroup": 101, "limit": 10 }
```

Recorded calls, asked of the recorder: answered with [`calls`](#calls) and the same `request`.
Every field but `request` is optional, and each narrows the calls:

| Field | |
|---|---|
| `system` | A system's short name (its sites' old names count as it). Talkgroup and radio numbers are a system's own: without one, each system's |
| `talkgroup` | Calls on it |
| `unit` | Calls that radio talked on |
| `from`, `to` | Unix ms: calls that started at or after `from`, and before `to` |
| `cursor` | The last page's `next`, for the page after it |
| `limit` | Calls on a page, 1 to 500; 100 when left out |
| `path` | The call filed at this path alone (a `call.concluded`'s `path`, an alert's): one call fetched by what the store keys it by (since SDK 0.23.0) |

The recorder answers from its call store (the calls it indexes, `storage.retentionDays` of them),
the latest calls included; with the store off, from the recent calls alone. Ask this way rather
than opening the recorder's database: its tables change between versions.

### `settings.save`

```json
{ "type": "settings.save", "request": 4, "settings": { "serverName": "County Fire" } }
```

Save some of the plugin's own settings, as if typed in on its form: each key of `settings`
replaces that setting (`null` removes it), and the rest stay. The recorder writes them to its
config, sends them back as [`settings`](#settings), and answers with
[`settings.saved`](#settingssaved). It refuses when the save would restart the plugin: the plugin
has to have `live_settings`, no system may have settings of its own for it, and every setting it
needs has to stay set. With several copies, the settings are those of the copy that saves them. See [Saving its own settings](../../plugins/writing-plugins.md#saving-its-own-settings).

### `action.result`

```json
{ "type": "action.result", "request": 7, "ok": true, "message": "Sent a test to Discord" }
```

The answer to an [`action`](#action), with its `request`.

## Exit status

| Status | Meaning | The recorder |
|---|---|---|
| 0 | Stopped as asked | Nothing |
| 78 (`EXIT_CONFIG`) | Can't run with these settings | Shows the error, and doesn't restart it until its settings change or recording next starts |
| Anything else, or a signal | Crashed | Restarts it after 1 s, doubling to at most 60 s, back to 1 s once it has run for a minute |

## Delivery

Each plugin has a queue of 1024 messages. What happens when it's full, and what's never dropped, is
in [Order and loss](events.md#order-and-loss).

## Settings schemas

`config` and `system_config` are [JSON Schema](https://json-schema.org) objects. The recorder's
settings form understands this subset. In Rust the SDK makes them from your settings structs
([Settings](../../plugins/writing-plugins.md#settings)); an extension goes on a field with
`#[schemars(extend("x-ref" = "destinations"))]`, or on a struct used as an array's items with the
same attribute on the struct.

| Schema | Drawn as |
|---|---|
| `{"type": "object", "properties": {…}, "x-order": [keys]}` | A group of fields, in `x-order` (else in key order) |
| `{"type": "string"}` | A text box |
| `…, "x-secret": true` | A password box: hidden as it's typed, behind **Show** |
| `…, "format": "uri"` | A text box that checks for a URL |
| `…, "x-multiline": true` | A text area |
| `{"type": "integer"}`, `{"type": "number"}` | A number box; `minimum` and `maximum` apply |
| `{"type": "boolean"}` | A switch |
| `{"enum": [...], "x-enum-labels": [...]}` | A menu; the labels are what it shows |
| `{"type": "array", "items": {"type": "string"}}` (or numbers) | A comma-separated list |
| `{"type": "array", "items": {"type": "object", …}}` | Groups, added and removed one by one |
| `{"type": "array", "items": {"enum": [...]}}` | The choices, to tick |
| `"x-system": true` on a string | A menu of the recorder's systems (short names); follows renames |
| `"x-systems": true` on an array of strings | The recorder's systems, to tick; follows renames |
| `"x-talkgroups": true` on an array of strings | Talkgroups, typed as everywhere in the app (spaces, commas or semicolons between; `1000 - 1099` one range), and each checked. The SDK's `Talkgroups` sets it |
| `"x-signals": true` on an array of strings | Every system's [signals](../../guides/signals.md), to tick, as `system:ID` |
| `"x-ref": "<list>"` | Items of the top-level array `<list>` (by their `id`, else their `name`): a menu on a string, items to tick on an array. Renaming an item renames what names it |
| `"x-tones": true` on an array of objects | Tones to type in, each `pattern`, `tonesHz`, `digits`, `knox`, `lengthsS` and `extraTolerancePct` (a [signal](../../configuration/systems.md#signals)'s fields), with ▶ and a note of what the recorder would match within |
| `"x-summary": ["{field}", "{field\|fallback}", …]` on an object in an array | Its line in the list: each segment with its fields read as the form shows them (a choice by its label), left out when a field in it is empty (and has no fallback) or doesn't apply |
| `"x-title": "<field>"` on an object in an array | Each item is titled by that field and opened to edit, one at a time, rather than all shown at once |
| `"x-when": {"<field>": <value or [values]>}` | Shown only while the object's other fields are so (a webhook's URL only for `"type": "webhook"`); hidden, it keeps its value |
| `"x-enabled-when": {"<field>": <condition>}` | Can be set only while the object's other fields are so: when not, it's shown switched off and greyed, and keeps its value. A condition is a value, a list of values, `{"pattern": "<regular expression>"}` (the field's text matches, in either case) or `{"not": <any of these>}`; `x-when` takes the same. A field not set counts as its `default`. For what only applies with another setting as it is (what only the user's own server takes): the plugin must leave it out then too, since an older recorder still offers it |
| `"readOnly": true` | Shown, not edited: what the plugin fills in itself with `settings.save` (a name it looked up). One that's also `"format": "uri"` shows the address with a button that opens it in a new tab and one that copies it. On an array of objects, a list the plugin fills in (channels it looked up from a service, say): counted, each item its `x-title` over its `x-summary` line, opened with **View** to its fields as the plugin has them (its `x-actions` buttons too), nothing to add, remove, switch or type over; it scrolls when it's long |
| `"x-fixed": true` on an array of objects | A list whose items the plugin fills in (with `settings.save`) and the user sets up: shown as a `readOnly` one is, but each item is opened with **Edit** to its fields, those marked `readOnly` themselves shown and the rest edited (**View** when there are none to edit), and switched by its `enabled`. Nothing to add or remove. The user's edits are in the settings the plugin gets back: when it looks the list up again, it keeps each item's edited fields (matched by its own key, such as an id) in what it saves, or they're lost. An older recorder draws an ordinary list, so a plugin still puts back what's added or removed |
| `"x-open": "…"` | A read-only web address's open button's label (default "Open") |
| `"x-callout": true` on a `readOnly` text | Its value large, in a box of its own, with a copy button: for what the user has to find at a glance and read off, such as a code to match against another screen. An older recorder shows it as any `readOnly` text |
| A number with both `minimum` and `maximum` | A slider with its box to type in (in Rust, `#[schemars(range(min = 0.0, max = 60.0))]`) |
| `"x-slider": true` | A number drawn as a slider alone, from `minimum` to `maximum`, in steps of `multipleOf`, its value shown beside it (both bounds needed), for a level like "+3"; saved once it's let go, not at each step |
| `"x-advanced": true` | What few change: folded under **More**, below the other settings, and open by itself once one is set. A required field is never folded. In Rust, `#[schemars(extend("x-advanced" = true))]` |
| `"x-actions": [{"id", "label", "hint"}]` on an object | Buttons under it (an array's item, or the whole settings): pressed, the plugin is sent [`action`](#action) with the object as edited. A button with `"x-enabled-when": {"<field>": <condition>}` (as a field's) can be pressed only while the object's fields are so, and is greyed when not: a Connect button once a field the plugin fills in says it's connected. An older recorder leaves it pressable, so the plugin still answers it |
| `"x-required": true` | Must be filled in, as `required` on its object |

On any field: `title` (the label; the key spelled out if there's none), `description` (help text
under it) and `default`. A title that ends with a unit (`, s`, `, ms`, `, min`, `, minutes`, `, days`, `, MB`, `, Hz`, `, kHz`, `, MHz`, `, dB`, `, ppm`, `, %`, `, kbps`) has the unit shown inside a number's box and left out of the label ("Shortest upload, s" shows as **Shortest upload** with "s" in the box). A `description` longer than 64 characters is cut at its first pause (` · `, `. `, `: `, `; ` or ` (`) and the whole of it goes behind an ⓘ beside the label, so put the part that matters first. Beside a field, Setup says where its value is from: in a system's settings, an empty field that the copy sets says "from <copy name>" and one set there has a dot; in a copy's settings, a field changed from `default` has a dot.

On an object: `required`, the keys that have to be filled in. Until they are, the recorder shows
the plugin (for `config`) as **Needs setup**. A system counts as needing setup for a plugin only when a field marked `x-required` in `system_config` is empty. It doesn't stop the
user saving without them, so a plugin still checks.

The form doesn't draw maps or enums that carry data.
