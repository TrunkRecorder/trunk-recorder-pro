# Rdio Scanner

This page covers the Rdio Scanner plugin: what it sends, its settings, and how to set it up.

[Rdio Scanner](https://github.com/chuot/rdio-scanner) is a web scanner you run yourself: it takes
calls from recorders and plays them in a browser, like a scanner. The plugin uploads each call your
recorder records to your Rdio Scanner server. It does what Trunk Recorder's Rdio Scanner uploader
plugin does.

| | |
|---|---|
| Plugin id | `rdioscanner` |
| Hears | recorded calls |
| Audio | M4A when there's an encoder, WAV otherwise |
| Source | [github.com/TrunkRecorder/trunk-plugin-rdioscanner](https://github.com/TrunkRecorder/trunk-plugin-rdioscanner) |

## What it needs

- **An Rdio Scanner server**, with an API key (from the API keys section of its administration
  page) and a system set up in it for each system you upload. Note each system's ID there.
- **Optionally, an M4A encoder.** Calls go as M4A when there's one (about a tenth the size), and as
  WAV when there isn't. macOS has one built in; on Linux and Windows, install
  [ffmpeg](https://ffmpeg.org). See [M4A audio](README.md#m4a-audio).

## Setting it up

1. On **Setup** > **Plugins** > **Install**, find **Rdio Scanner** under **Find plugins** and press
   **Install** (or run `trunk-pro plugin install rdioscanner`).
2. In **Setup** > **Plugins**, turn **Rdio Scanner** on and fill in **Server** (the address you
   open Rdio Scanner with in a browser, like `http://192.168.1.20:3000`) and the **API key** from
   Rdio Scanner's administration page.
3. Under it, open each system you upload and fill in its **System ID** in Rdio Scanner. Turn off the
   systems you don't upload (the **Systems** chips).
4. Optionally limit a system's talkgroups: in its section, under **Talkgroups**, choose **Only these** or **All but these**,
   and list them (see [Choosing talkgroups](../configuration/plugins.md#choosing-talkgroups)).
5. Start recording, or if you're recording already, the plugin restarts with the new settings. Its
   log lists what it uploads (`uploading dcfd as system 1`), and **Plugins** > **Health** shows the
   server as **Rdio Scanner at 192.168.1.20:3000**, up or down.

## Settings

One copy of the plugin uploads to one Rdio Scanner with one API key. To upload to a second Rdio
Scanner, or some systems with another key, **Add a server** on its card in Setup > **Plugins**: each copy
has its own server, key and systems ([Copies](../configuration/plugins.md#copies)).

For the copy (Setup > **Plugins**, or the copy's `settings` in `config.json`):

| Key | Required | Default | Type | Description |
|---|---|---|---|---|
| `server` | ✓ | | string (URL) | **Server.** Your Rdio Scanner's web address, the one you open it with. Calls go to `<server>/api/call-upload`. |
| `apiKey` | ✓ | | string | **API key.** From the API keys section of Rdio Scanner's administration page. One key uploads every system the copy is on for (Rdio Scanner can limit a key to some systems). |

For each system (its section under the copy, or its `plugins.rdioscanner` in `config.json`, by copy number):

| Key | Required | Default | Type | Description |
|---|---|---|---|---|
| `systemId` | ✓ | | integer | **System ID.** The system's ID in Rdio Scanner. A system without one isn't uploaded. |
| `talkgroupMode` | | `"all"` | `"all"`, `"only"` or `"allBut"` | **Talkgroups.** Every talkgroup, only some, or all but some. See [Choosing talkgroups](../configuration/plugins.md#choosing-talkgroups). |
| `talkgroupAllow` | | (none) | list | **Only these.** With `"only"`: upload these and no others. |
| `talkgroupDeny` | | (none) | list | **Except these.** With `"only"` or `"allBut"`: never upload these. |

A site that's a system of its own in Rdio Scanner gets its own **System ID** in its row of the
system's section (`perSite`), uploaded with the copy's key.

```json
{
  "plugins": { "rdioscanner": { "nextCopyId": 2, "copies": [
    { "id": 1, "enabled": true, "settings": { "server": "http://192.168.1.20:3000", "apiKey": "your-rdio-scanner-api-key" } } ] } },
  "systems": [
    {
      "id": 1,
      "shortName": "dcfd",
      "sites": [{ "controlChannelsHz": [857987500] }],
      "plugins": { "rdioscanner": { "1": { "systemId": 1 } } }
    }
  ]
}
```

The plugin won't start without a server or an API key, without at least one system with a system
ID, or with a talkgroup list entry that isn't a talkgroup, a range or a pattern. Ranges
(`1000-1099`) and the menu are plugin 0.1.6 and later. The key and server set once per copy are
plugin 0.2.0 and later; before, each system had its own key (a config from then is
[upgraded](../configuration/plugins.md#upgrading-from-before-copies) to copies).

## What it sends

For each recorded call of a system with a system ID, the plugin sends the call's audio and the
fields Trunk Recorder sends:

- talkgroup, and its names: your talkgroup file's alpha tag as Rdio Scanner's label, its group tag
  as Rdio Scanner's tag, its description as the name, and its group
- frequency, and each frequency used during the call with its error and spike counts
- start time
- the radios heard, with their names (from your unit names, or else the talker alias heard over
  the air)
- the talkgroups patched with it, when it was patched
- the system's ID, and its short name as the system label

**Encrypted calls are never sent**, and neither are calls on talkgroups your lists leave out. Both
are marked skipped.

## When an upload fails

- **The server can't be reached, or has a server error.** The call is tried again after 10 seconds,
  1 minute, 5 minutes and 15 minutes; after that it's marked failed. While calls are waiting, the
  plugin shows **Needs attention**.
- **Recording stops with calls still waiting.** They're saved in
  `plugin-data/rdioscanner/queue.jsonl` and uploaded when recording starts again.
- **The server refuses the call**: a wrong API key (*Rdio Scanner refused the API key*), missing
  details, or another HTTP 4xx error other than 408 or 429. The call is marked failed and not tried
  again.

Whether a failed call's files are kept follows your **Archive** settings (**Keep when a plugin
fails**): see
[What happens to the files](README.md#what-happens-to-the-files).

## Coming from Trunk Recorder

**Setup → Systems → Import…** brings over Trunk Recorder's `rdioscanner` plugin entry: its
`server`, and each system's `apiKey`, `systemId`, `talkgroupAllow` and `talkgroupDeny` (matched
by short name), with the **Talkgroups** menu set to match.
