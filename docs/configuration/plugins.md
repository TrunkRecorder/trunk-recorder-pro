# Plugins

Plugins are separate programs the recorder runs while it records: uploaders, streamers, scripts. The
config says which run and with what settings: each **copy** of a plugin, with its settings for the
whole recorder, under the top-level `plugins`, and its settings for each system under that system's
`plugins`. This page lists those keys. For installing, updating and setting up plugins, see
[using plugins](../plugins/README.md) and each plugin's own page.

```json
{
  "configVersion": 1,
  "plugins": {
    "openmhz": { "nextCopyId": 2, "copies": [
      { "id": 1, "enabled": true, "settings": { "server": "https://api.openmhz.com" } } ] }
  },
  "systems": [
    { "id": 1, "shortName": "dcfd", "type": "p25", "sites": [{ "controlChannelsHz": [857987500] }],
      "plugins": { "openmhz": { "1": { "apiKey": "...", "systemName": "dcfd" } } } }
  ]
}
```

Plugins are installed from the **Plugins** page, or with `trunk-pro plugin install <id>`, into
`plugins/<id>/` beside the config file. Installing one doesn't turn it on; the config does. Setup's
**Plugins** tab edits every key on this page for you, with forms built from each plugin's own
description of its settings: each copy, its systems, and each system's settings for it. Plugins are a
desktop feature; the browser version has none.

A config from before copies (no `configVersion`) is upgraded when it's read, and saved, the old one
kept beside it as `config.json.before-<version>`: see [Upgrading from before copies](#upgrading-from-before-copies).

## Copies

Most plugins run once: one copy. Another copy is the same plugin run again with settings of its own,
to upload to a second server, say. **Each server is its own copy**: a copy has one server (and, for
Rdio Scanner, one API key), and the systems it's on for. A system that should go somewhere else goes in
another copy. In Setup → Plugins, **Add a copy** (**Add a server**, for a plugin with a server of its own) on a plugin's card adds one.

The top-level `plugins` object is keyed by plugin id. Each entry:

| Key | Required | Default | Type | Description |
|---|:---:|---|---|---|
| `copies` | ✓ | | array | Each copy of it (below). A plugin with no entry is off |
| `nextCopyId` | | | integer | The number the next copy added gets: above every copy's, so a removed copy's number is never given again |
| `path` | | `""` | string | Run this executable instead of the installed one, for every copy: a build of your own, while developing a plugin. Use an absolute path |

Each copy:

| Key | Required | Default | Type | Description |
|---|:---:|---|---|---|
| `id` | ✓ | | integer | Its number: 1 for the first. It's the copy's for good, even when others are removed, so what names it stays right |
| `name` | with 2+ copies | `""` | string | What it's called; each copy of a plugin its own. Its card in Setup and its notes go by it |
| `enabled` | | `false` | bool | Run it while recording |
| `settings` | | `null` | any | Its settings for the whole recorder, as the plugin's own schema describes them (the `config` schema in its manifest; `trunk-pro plugin describe <executable>` prints it): its server, say |
| `shareDecrypted` | | `false` | bool | Give it calls decrypted with your keys (their audio and files). See [Decrypted calls](../plugins/README.md#decrypted-calls) |
| `systemsOff` | | `[]` | integer array | The systems (by `id`) it's turned off for: nothing about them is sent to it (of `totals`, their sites' and channels' figures; the radios' still are). In Setup: **Systems** on the copy |
| `sitesOff` | | `[]` | integer array | The sites (by their `id`) it's turned off for: their radio activity, status and log lines aren't sent to it, nor a call only they heard. In Setup: **Sites** on the copy |

```json
"plugins": { "rdioscanner": { "nextCopyId": 3, "copies": [
  { "id": 1, "name": "Home",   "enabled": true, "settings": { "server": "http://192.168.1.20:3000", "apiKey": "..." } },
  { "id": 2, "name": "County", "enabled": true, "settings": { "server": "https://rdio.example.org", "apiKey": "..." },
    "systemsOff": [3] } ] } }
```

Each copy runs as a process of its own. Copy 1 goes by the plugin's id (`rdioscanner`) and copy N by
`rdioscanner#N`: in the log, in [delays](#delays), and in its data folder (`plugin-data/rdioscanner#2/`).
A plugin is told which copy it is (`hello.copy`), though most needn't care. Unknown keys in an entry are
dropped on save. A copy's number never changes, and removing a copy removes its systems' settings and
the delays that named it.

## Per-system settings

Each trunked or conventional system's `plugins` object is keyed by plugin id, and then by copy number.
What goes inside is whatever that plugin's per-system schema (`system_config` in its manifest) asks
for: typically the system's name or ID on the service, and for some services its API key.

```json
{ "id": 2, "shortName": "wmata", "type": "smartnet",
  "plugins": { "openmhz": { "1": { "apiKey": "...", "systemName": "wmata" } },
               "rdioscanner": { "1": { "systemId": 4 }, "2": { "systemId": 11 } } } }
```

A copy is told of each system it's on for, with that system's settings for it (none, when the system
has none). Plugins know each system by its `shortName` and its `id`. Renaming a system in Setup carries
its plugin settings with it; renaming it by hand in the file is fine too, since the settings live inside
the system. In Setup, they're edited on the plugin's card in **Plugins**: a section for each system the
copy is on for.

### Changing a copy's settings for one system

`override` in a system's settings for a copy changes those of the copy's `settings` the plugin lets a
system set again (`system_overrides` in its manifest), for that system alone. Settings it leaves out
are the copy's. A plugin never lets a system change its server: another server is another copy.

```json
{ "shortName": "dcfd", "type": "p25",
  "plugins": { "openmhz": { "1": { "apiKey": "...", "systemName": "dcfd", "override": { "minUploadS": 5 } } } } }
```

Any other key is ignored, with a warning in its log; its card in Setup → Plugins lists the systems
with such keys (**Ignored overrides**), and **Remove** clears them.

### Settings for each site

`perSite` in a system's settings for a copy gives each of its sites, by the site's `id`, its own
values for those of the plugin's per-system settings the plugin lets a site set again
(`site_overrides` in its manifest). Settings a site leaves out are the system's.

```json
{ "shortName": "dcfd", "type": "p25",
  "sites": [{ "id": 7, "name": "north", … }, { "id": 8, "name": "south", … }],
  "plugins": { "broadcastify": { "1": { "apiKey": "...", "systemId": 42,
                                        "perSite": { "8": { "systemId": 77 } } } } } }
```

A call south heard goes to Broadcastify system 77, and one only north heard to 42. In Setup, each site
has a row of its own in the system's section. Keys the plugin doesn't offer are ignored, with a warning
in its log. Each site gets its `id` when the config is read, and keeps it through renames.

### Upgrading from before copies

Before `configVersion` 1, a plugin's entry held one set of settings and switches (`enabled`,
`settings`, `shareDecrypted`, `systemsOff`, `sitesOff`) for every copy, and a second copy was the
second of a list in each system's settings. Such a config is upgraded as it's read, and saved (the old
file kept as `config.json.before-<version>`); the log says what changed:

- The plugin's entry becomes its copy 1, and each copy in the systems' lists becomes a copy of its own
  with the same number, on for the systems that had it.
- A setting every system on a copy overrode alike becomes the copy's own.
- A server a system overrode, and Rdio Scanner's API key (now the copy's), set apart by some systems,
  becomes a copy of its own: one for each server and key, named after its server, the copy keeping
  what most of its systems had. A site with an Rdio Scanner key of its own gets a copy on for that site
  alone. A system with no Rdio Scanner key stays off, as it uploaded nothing.
- MQTT's **Disable system reports** (`disableSystems`) becomes the copy's `systemsOff`.

A config with a newer `configVersion` than the recorder reads is refused, saying so, rather than read
wrong: update the recorder, or use the config kept from before.

## Choosing talkgroups

Everywhere the recorder takes a list of talkgroups (an uploader's talkgroups for a system, a
delay, a signal) it reads the entries the same way:

| Entry | Means |
|---|---|
| `8001` | That talkgroup |
| `1000-1099` | Every talkgroup from 1000 to 1099, both included (`1099-1000` works too; spaces around the dash are fine) |
| `507*` | Every talkgroup whose number starts with 507: `*` stands for any digits, any number of them |
| `12???` | Every five-digit talkgroup starting with 12: `?` stands for one digit |

Separate entries with commas, spaces or semicolons: `1001 1000-1099, 507*`. The form says when an
entry is none of these, and a plugin with such an entry won't start, naming it (*dcfd's
talkgroups: "10O1" isn't a talkgroup…*).

The uploaders (OpenMHz, Broadcastify, Rdio Scanner) have a **Talkgroups** menu in each system's
section of their card:

| Choice | `talkgroupMode` | Uploads |
|---|---|---|
| **Every talkgroup** | `"all"` | Every talkgroup |
| **Only these** | `"only"` | The talkgroups in its list (`talkgroupAllow`), less any in **Except these** (`talkgroupDeny`) |
| **All but these** | `"allBut"` | Every talkgroup but those in its list (`talkgroupDeny`) |

It's the same picker as a system's **Talkgroups recorded**
([Talkgroups and units](../guides/talkgroups-and-units.md#choosing-what-to-record)): each entry is a
chip with its talkgroup's name, or how many of the system's talkgroups a range or pattern takes,
and the system's talkgroups are suggested by number and name as you type.

**Only these** needs at least one entry: with none, the plugin won't start. A list
the choice doesn't use is kept, hidden, for when it's chosen again. With no
`talkgroupMode`, the plugin takes every talkgroup, whatever the lists say.

```json
"plugins": { "broadcastify": { "1": { "apiKey": "…", "systemId": 1234,
  "talkgroupMode": "only", "talkgroupAllow": ["1000-1099", "507*"], "talkgroupDeny": ["1050"] } } }
```

## Delays

Plugins can be given calls late: a while after they end, for talkgroups that are sensitive, or for a
service that asks for a delay. Delays are rules in a `pluginDelays` list, at the top of the config
(every system) and in any trunked or conventional system (that system). Each rule picks calls by its
keys, and a key left out picks everything:

| Key | Required | Default | Type | Description |
|---|:---:|---|---|---|
| `plugins` | | every plugin | array | Plugin ids. Copy 1 of a plugin is its id, copy N `id#N` ([Copies](#copies)) |
| `talkgroups` | | every talkgroup | object | Which talkgroups, as a system's [`recordTalkgroups`](systems.md#talkgroups-recorded-recordtalkgroups) and a plugin's settings pick them: `talkgroupMode` `all`, `only` (`talkgroupAllow`, less any in `talkgroupDeny`) or `allBut` (`talkgroupDeny`). Entries are numbers, ranges (`"1000-1099"`) and patterns (`"507*"`, `"12?45"`), as strings or numbers ([Choosing talkgroups](#choosing-talkgroups)) |
| `delayS` | | `0` | number | How long, in seconds (Setup asks in minutes). `0` is no delay, to let something through that a broader rule delays |

```json
{
  "pluginDelays": [{ "plugins": ["openmhz"], "delayS": 120 }],
  "systems": [
    { "shortName": "dcfd", "type": "p25", "sites": [{ "controlChannelsHz": [857987500] }],
      "pluginDelays": [
        { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1000-1099"] }, "delayS": 1800 },
        { "talkgroups": { "talkgroupMode": "only", "talkgroupAllow": ["1000-1099"] }, "plugins": ["rdioscanner"], "delayS": 0 },
        { "plugins": ["openmhz"], "delayS": 0 }
      ] }
  ]
}
```

When several rules pick the same call for a plugin:

1. A rule that **narrows** another replaces it. A rule narrows another when it picks only calls the
   other picks: a system's rule narrows a top-level one, a rule naming talkgroups narrows one that
   doesn't, and a rule naming plugins narrows one for every plugin. (Talkgroups are compared as
   written: only `1001` is inside only `1001, 1002`, but not inside only `1000-1099`. A rule is
   inside one that leaves some out only when it leaves those out too, so "all but 1001" narrows a
   rule for every talkgroup, but "only 1001" and "all but 2000" are compared by length.)
2. Of the rules left, the **longest** delay wins.

So a sensitive system's or talkgroup's delay is never cut short by a plugin's own delay, while a
system can still change one plugin's delay for itself. With the example above, OpenMHz gets
dcfd's talkgroups 1000–1099 after 30 minutes and dcfd's other calls at once (its own `0` narrows
the top-level 2 minutes), and other systems' calls after 2 minutes. Rdio Scanner gets everything at
once. Every other plugin gets 1000–1099 after 30 minutes.

**Don't delay Broadcastify Calls.** It refuses a call that reaches it more than 15 seconds after the
call's end, so a delayed call never gets there: it fails. That goes for a rule for every plugin too,
as the one for 1000–1099 above. To keep sensitive talkgroups from Broadcastify, leave them out in the
plugin's **Talkgroups** ([Choosing talkgroups](#choosing-talkgroups)).

In the app, each delay's talkgroups are picked as a system's recorded talkgroups are: **Every
talkgroup**, **Only these** (with a list, and another of those to leave out) or **All but these**
(with the list to leave out), each entry named from the system's talkgroup file. To delay
everything on dcfd for 30 minutes but its talkgroup 1001, add one delay of 30 for **All but these**
`1001`:

```json
"pluginDelays": [{ "talkgroups": { "talkgroupMode": "allBut", "talkgroupDeny": ["1001"] }, "delayS": 1800 }]
```

A config with a list that isn't talkgroups, or **Only these** with none listed, is refused, as
`recordTalkgroups` is.

What a delay holds back, for each plugin it applies to:

- **Finished calls** wait in `plugin-hold/` beside the config, one file each, so a restart doesn't
  lose them. When their time comes, they go to the plugin if it's running and recording has started.
  A call waiting for a plugin that's no longer running (turned off, removed), or no longer allowed
  decrypted calls, is dropped, and the plugin's log says so.
- **Live events** about the call (it starting and ending, a unit's activity on its talkgroup) are
  delayed the same, in memory only.
- **Live audio** of a delayed call isn't streamed to that plugin at all.

If another plugin fails on a call meanwhile, that's remembered too, so **Keep when a plugin fails**
(`archiveFilesOnFailure`) keeps its files after a restart as it would without one.

A call's files stay until every plugin it was held for has had it: the plugin's hour to report on a
call counts from when it's given the call. With a RAM spool, held calls wait there; the spool's
sweep for forgotten files waits the longest delay longer.

In Setup, the **Delays** section under the plugin cards on **Plugins** > **Settings** holds every rule
in one table: each row has the **System** (every system, or one), its **Talkgroups**, the **Plugin**
and the **Delay** in minutes (on a phone each rule is a card of its own), and **Add a delay** adds a
row. Under the table, **In effect** says what the rules come to for each system. A system's card
shows each plugin's delay beside it in its **Call path**; clicking it (or **+ Delay**, when there is
none) jumps to the table. The Plugins page shows how many calls are waiting for each plugin.

## When changes apply

A change to the delays applies at once, without restarting the plugins, to the calls already
waiting too: shortening one lets them go sooner.

A change to a plugin's recorder-wide `settings` alone is sent to the running plugin as it runs, if
it takes its settings that way. Otherwise a change to one plugin's settings (its `settings`, a
system's or site's settings for it, `systemsOff`, `sitesOff`, `shareDecrypted`) restarts that plugin
alone, at once, even while recording: it finishes what it was already sent, and what comes
meanwhile waits for it. Turning a plugin on or off, its `path`, a copy more or fewer, or
`recording.m4a` restarts all the running plugins. The OpenMHz, Broadcastify, Rdio Scanner
and upload-script plugins save calls still waiting in `plugin-data/<id>/queue.jsonl`, so a restart
doesn't lose them.

## Files

Installed plugins (`plugins/<id>/`), their data (`plugin-data/<id>/`), calls waiting out a
[delay](#delays) (`plugin-hold/`) and the plugin store's index are kept beside the config file: see
[Files kept beside the config](README.md#files-kept-beside-the-config).
