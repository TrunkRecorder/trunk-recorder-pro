# Architecture review, 2026-12-24

Reviewed at main `57077f3c`, 40 merges and about 23,500 added lines after the
last review's fixes landed (`e65be723`, 2026-12-12; tracker
`architecture-review-2026-12-12.md`). Eleven of the merges were contributor
PRs. The question: did the range bring architectural drift or duplication,
looked at as a whole and not PR by PR, with one shared helper per question as
the standard.

Six read-only reviewers: finding signals and DSP, plugins and SDK, server and
wire, the app layer (config, names, directory, RadioReference), the web, and
one tracing concepts end to end. Nothing was built, run or changed.

How to read the marks:

- **V**: I read the cited code myself and the claim holds (by reading; no
  failing run backs any of these).
- **R**: a reviewer reported it; not re-checked. Confirm before fixing.

## Verdict

The mechanisms held again. Passive finding runs inside each source's own
channelizer and opens no radio; `identify::Identifier` is the one answer to
"what is this signal" for one-pass scans, repeating scans and passive finding;
`NoiseFloor` replaced the old slice helpers. A plugin copy is a `CopyId` and
its label everywhere (host, archive, hold, delays, problems), counts are made
once in `Runtime::count`, and sends still pass `may_take`. There is one
`Connection` under both web clients, one `ListenFilter::wanted`, one deflate,
and every doubling wait in Rust is the shared `Backoff`. RadioReference edits
go through `edit_config` / `accept`, its channels are read by
`channels::parse`, and directory, RadioReference and sites-file imports share
one `Bundle` → `addSystem` path. Radio ranges are one `radios()` parser.
Setup's search indexes the rendered pages, redraws go through `frame.ts`, and
talkgroup picking is one picker on the recorder's wasm rule. No access leak to
View was found in the eight new commands, five new messages or new config
fields. The plugin-copies migration is contained in `migrate/` and
`retired.rs`.

The drift has one shape this time: **the recorder got a rule, and the browser
kept or grew its own copy of it.** Where the last review found second models
inside Rust, this one finds Rust and TypeScript each answering the same
question, in six of the seven themes below, and in three of them the two
already give different answers. Most costly first:

1. **Found signals: "is this ours", "which channel is it on" and "is it the
   same signal" are each answered in Rust and again in the browser**, and an
   ordinary scan goes around the Rust rule.
2. **Plugin copies: identity went per copy, the verdicts stayed per plugin.**
   Needs setup, health, "takes settings live" and "takes calls" are judged by
   the recorder and again by the page.
3. **The Delays page resolves delay rules itself**, and is wrong for ranges.
4. **Site names have three records of where a name came from, none of them
   `Origin`**, and two matchers for "which of my sites is this".
5. **RadioReference is clean in the middle and its own at the edges**: its own
   state file, no `Backoff`, a ninth HTTP agent, a third request/answer waiter,
   its find flow written twice.
6. **The wire: docs still describe the removed `quit`**, and the close codes,
   frame types and unit-name rules in `client.js` are tied to Rust by comments.
7. **Web leftovers**: figure colours from hand-written thresholds, formatters
   outside `fmt.ts`, two short-name rules.

One fix serves themes 1 to 4: export the Rust rule through
`trunk-web/src/rules.rs` (as `receivers`, `hzOf` and `talkgroups_picked`
already are), or send the verdict, and delete the TypeScript.

## 1. Privacy and access

No leak found. **R** The eight new commands (`foundIgnore`, seven
`radioReference*`) need Control by `Command::needs`' default and are in the
server's permission table. `radioReference` status is Control-only and carries
the user name, never the password; the login is written with
`files::write_private`. `found` goes to everyone, as `survey` does.
`callsUnreported` is a plugin problem and withheld from View.

One convention to keep in mind: `radioReferenceFound` / `Done` / `System` /
`Preview` are `Everyone` by `audience()` and safe only because they are sent as
replies to a Control command (as `tokenCreated` is). Publishing one would leak.

## 2. Bugs found on the way

| # | Bug | Scenario | Mark |
|---|---|---|---|
| B1 | A system's own voice channels are listed as "New" | P25 system whose voice channels aren't in its config; an ordinary scan on a spare radio while it records. `tell_found` → `FoundList::scan` never asks `Ours` (`trunk-app/src/survey.rs:324`); `keep_found` checks only conventional rows. `told_of` calls `owned` only on a first insert, so it stays | V (code), not reproduced |
| B2 | Air-band found frequencies are fractions of a hertz | `channel_hz` multiplies by 25000/3 without rounding (`found.rs:32`). `Found.tsx` looks codes up by `String(f.freqHz)` against a rounded key, and Add writes the fraction to the config. Its test rounds first | V |
| B3 | The setup guide adds VHF control channels on the wrong raster | `Onboarding.tsx:688` `raster` is always 6.25 kHz; `channel_hz` uses 2.5 kHz on 137–174 MHz. 155.7525 is added as 155.7500 | V |
| B4 | A healthy plugin reads "Needs setup" after "Add a server" | `Plugins::judge` unions `unset` over every copy, off ones included (`manage.rs:529`); `usePluginStatus` shows it if any copy is on (`Plugins.tsx:1432`) | V |
| B5 | The Delays page shows a shorter delay than is applied | Rules "1000-1099: 30 min" and "1001: 5 min": the recorder waits 30 min for 1001 (`TalkgroupFilter::passes`); the page compares list entries as text (`Delays.tsx:71`, `:86`) and shows 5 | V |
| B6 | A plugin's failure is forgotten across a restart | Plugin A fails a call still held for B; restart. `Archive::save` drops entries whose remaining plugins are all held (`archive.rs:298`), the hold's `Ticket` has no `failed`; B succeeds and the files go despite `archiveFilesOnFailure` | V (the filter), R (the effect) |
| B7 | Directory site names are shared back as the user's own | Import a directory system, or "Look up names" then add that neighbour: the name lands in `site.name` with no provenance (`directoryImport.tsx:262`, `controller.ts:2483`); `share.rs:363` can only say `radioReference` or nothing | V (share side), R (the two paths) |
| B8 | Ticking Ignore on a RadioReference talkgroup makes shares call its text the user's | `Session::set_talkgroup` always stamps `Edited` (`session.rs:1212`); the store's `stamp` does so only when names change, and `runtime.rs:1029` throws the stamped origin away | V |
| B9 | A RadioReference update changes talkgroups, then is refused | `merge_talkgroups` runs before `edit_config` (`radioreference.rs:288`, `:290`). `name_sites`' uniqueness check ignores other systems' short names, which `Config::name_problem` refuses. `Updated.error` promises "the list is as it was" | V (order), R (trigger) |
| B10 | A failed daily RadioReference update waits 24 hours | The failure is recorded with `at = now` (`radioreference.rs:299`); `due` counts a day from `at`. A Pi with no network 60 s after boot skips the day | V |
| B11 | A RadioReference site can take another site's name | `site_name`'s frequency rule matches any frequency of a RadioReference site, voice included, against our control channels (`radioreference.rs:741`); `name_sites` passes only `expect`, not the identity heard | V (code), R (likelihood) |
| B12 | A sites import as LTR or SmartNet loses its LCN table / band plan | Those two are handled only in `radioReferenceBundle` when `rr.kind` is known (`directoryImport.tsx:176`); `asType` (`:116`) handles DMR, NXDN, EDACS | V |
| B13 | "Add sites…" can turn voice frequencies into control channels | When RadioReference marks no control channel, the bundle puts all frequencies in `controlChannelsHz` (`directoryImport.tsx:158`), and `updateSystem` unions them into a site you have (`:326`) | V (code); needs your judgement |

Older than the range, found on the way: `survey --freqs` reads MHz only, so
`--freqs 851012500` becomes 8.5e14 Hz, where `--ranges` beside it goes through
`channels::ranges_of` (`trunk-pro/src/survey.rs:213`) **V**; `with_retries`
sleeps 32 s after its last failure before returning the error
(`iq_send.rs:148`) **R**.

Smaller: held calls are deleted with `std::fs::remove_file`, errors ignored
(`hold.rs:183`, `:401`), outside `trunk_app::files` **V**; `opus_live.rs:2`
says 8 kbit/s, `BITRATE` is 12,000 **V**; RadioReference mode `d` stays `d` in
Rust and becomes `D` in the web **V**.

**Done 2026-12-24 (step 1):**
- B6: `Ticket.failed` is the one record. It was R; confirmed. `plugin-waiting.json` and the hold's files both carry it,
  and a failure after a call was held rewrites its hold file (`Archive::on_failed`), so a crash keeps it too.
- B8: `EngineCmd::Talkgroup` and `Session::set_talkgroup` take the `TalkgroupRow`; the origin is the row's.
- B13 (the owner: only marked control channels go on a site you have): `Bundle.controlGuessed`, set by
  `siteChannels`, which both RadioReference bundles use; `updateSystem` adds by `addChannels`. The others go to
  `voiceChannelsHz` for every kind, a DMR or NXDN site's watched list included, which was dropped before.
- `survey --freqs`: `channels::freqs_of`, over the same list reader as `ranges_of`. `with_retries` confirmed and fixed.
- Held calls' files go through `files` (`Hold::done_with`): deleted, else emptied, else tried again.
- Mode `d`: one rule, `trunk_core::trunk::radioreference_mode`, exported to the web's `rrMode`.
- Left for steps 4 and 5: B7, B9 to B12. For steps 2 and 3: B1 to B5.

## 3. Themes

### 3.1 Found signals: the rule is in Rust, and again in the browser

- **Is this frequency the recorder's own?** The rule is `Shared::want` over
  `Ours::has` (`trunk-app/src/stats/mod.rs:95`, `:145`): listed, granted or
  announced. Passive finding and repeating scans use it. An ordinary scan does
  not (B1), and keeps a narrower private copy, `SurveySession::conventional_hz`.
  **V**
- **Is it set up already?** `Config::listed_hz` (`config.rs:4388`) includes a
  DMR/NXDN site's `lcnTableHz` through `Site::voice_hz`. The page's `ownerOf`
  (`web/src/config.ts:726`) reads only `voiceChannelsHz` and the watched lists,
  so a signal on a channel-table frequency still shows "New" with Add. The Rust
  comment names `ownerOf` as its twin; no test compares them. **V**
- **Maybe system X?** `maybeOf` (`controller.ts:2583`), by NAC / colour code
  within its own `BAND_HZ = 15e6`, has no Rust counterpart. **V**
- **Which channel is a carrier on?** Three rasters: `found::channel_hz`
  (8.33 / 2.5 / 6.25 kHz), the guide's `raster` (6.25), and the licence key
  (`fccKey`, `licenses::request`, and `siteFrequencies` inlining it; 6.25).
  B2, B3. **V** (first two), **R** (licence key sites)
- **Same signal?** `SAME_SIGNAL_HZ` in Rust; a bare `6_000` at eight or nine
  sites in the web, one written `> 6000`. **V** (two sites), **R** (the rest)
- **Which of two readings is better?** `Survey::merge` (`survey.rs:1488`),
  `Reading::betters` (`found.rs:125`) and `named` in `FoundList::hear`
  (`found.rs:293`); the score is written twice. A P25 frequency now heard as FM
  is replaced but not reported as news. **R**
- **Is a carrier still up?** 6 dB over ±5 kHz in the scan probe
  (`survey.rs:510`), 5 dB over ±3 kHz in the finder (`finder.rs:34`), each with
  its own `METER_HALF_HZ`. **R**
- **Noise floor**: `ProbePart::on_block` (`survey.rs:549`) and
  `SnMonitor::spectrum` still take a median by hand; the probe's ratio includes
  the signal where the others subtract noise, so `Candidate::snr_db` means two
  things and `sitecheck` judges on it. `architecture.md:440` says all go
  through `NoiseFloor`. **V** (the probe), **R** (the rest)

- **Which site is this?** Three matchers in the web with different rules:
  `sameSite` (`config.ts:660`, tolerates a missing RFSS, ignores NAC),
  `siteKey` (`controller.ts:2536`, an exact string of NAC/SysID/RFSS/site) and
  the new `isRow` (`siteNames.ts:19`, the site number is enough). A control
  channel read without its RFSS is the same site to one and not to `addFound`,
  which then leaves the site's other control channel out. **V** (the three),
  **R** (the effect)
- **Does this source reach it?** `Placing::reaches` is the helper; the new
  finder writes it out (`finder.rs:225`), as `engine.rs:1278`,
  `conventional.rs:529` and `Setup.tsx:1733` already did. Same result today.
  **R**

Proposed: one method on `Shared` that takes a scan's readings through `Ours`;
`recall_own` clears what is already listed. Export one owner lookup,
`channel_hz` (rounded) and `same_signal` through `rules.rs`; the guide adds
from `s.found`. Score and comparison move beside `Signal` in `identify.rs`.
The probe uses `NoiseFloor`. `sameSite` under `addFound` and `isRow`.

**Done 2026-12-24 (step 2, with B1 to B3):**
- Own: every way of finding goes through `Ours` (`Shared::scan_found`, `found_signal`), control channels of a scan and
  what was already listed excepted; `recall_own` clears the list. `conventional_hz` is gone.
- Owner: `Config::owner_of`, `maybe_of` and `listed_hz` walk one list (`Config::listed`), exported as `Owners`; the
  page's `ownerOf` / `systemWithChannel` / `maybeOf` rules are gone. A DMR channel table counts.
- Raster: `found::channel_hz`, whole Hz, for the guide too. The license key stays apart, `config::fcc_hz`, for all.
- `same_signal` / generated `SAME_SIGNAL_HZ`; a web test finds bare copies. Better, replaces, news: `identify::Hearing`.
- Noise: `NoiseFloor::snr` in the probe, the monitor and the finder. Only readings where no carrier stood out moved
  (empty 1 to 3 dB, now 0). `find_peaks` keeps its own local floor.
- Carrier up: left as two, with a comment at each on why its width and threshold differ (4.8 dB over ±5 kHz, 3.4 dB over
  ±3 kHz: the same points as before, the noise now taken off).
- Sites: `siteAgrees` under `sameSite` and `isRow`; `siteKey` gone. `reaches` on `SourceConfig`, used by all four.

### 3.2 Plugin copies: per copy in identity, per plugin in verdicts

- **Needs setup**: `Launch::unset` unioned per plugin (`manage.rs:529`) against
  `wanting` in the page (`Plugins.tsx:1082`, from `missing` / `systemReady`).
  They differ for copies that are off (B4) and where every system overrides an
  empty required setting. `architecture.md` §8.2 calls `Launch` the one answer.
  **V**
- **Health**: the card's light is the problems list; each copy's row is
  `stateOf` on raw `runtime.state` (`PluginHealth.tsx:149`), which knows no
  notice, failing calls or unreported calls. A copy failing 40 % of its calls
  is green under an amber card. Also `queued > 20` is the page's own threshold.
  **R**
- **Takes settings live**: `Shared::live` (`host.rs:936`) also needs no
  per-system settings; the page asks only `!m.live_settings`
  (`Plugins.tsx:1328`), so it skips the Apply bar and the host restarts the
  copy on each field. **V**
- **Takes calls**: written at `Plugins.tsx:1079` and `Delays.tsx:96`, testing
  only `audio` / `call.concluded`. A `voice`-only plugin never gets "Share
  decrypted calls" and isn't offered delays. **V** (one site), **R** (the gap)
- **A copy's label** is parsed in `plugins::parse_label` (`mod.rs:86`) and
  inline in `Config::drop_gone_copies` (`config.rs:4545`), because trunk-app
  can't call trunk-pro. Removing a copy's references is written three times
  (that, `removePluginCopy` in the controller, `plugins::forget`). **R**
- **Adding a copy**: `PluginSetup::add_copy` has no caller outside tests
  **V**; the numbering really happens in `addPluginCopy` (`controller.ts:1669`)
  and again in the Trunk Recorder import (`Onboarding.tsx:1883`). **R**
- **API fit forked**: interfaces got `ApiFit` / `API_OLDEST`; plugins kept
  `api == 0 || api > API_VERSION` (`plugins/store.rs:123`) and a third form in
  `plugins/mod.rs:265`. `api: 0` reads "needs an update from its author" for an
  interface and "Needs a newer Trunk Recorder Pro" for a plugin. **V** (sites)

Proposed: `CopyRuntime` carries `needs` (keys and systems), `live` and its
verdict; the plugin's is the union over copies that are on. `copy_label` /
`parse_label` move onto `CopyId` in trunk-app, with one "forget this copy"
used by all three. `ApiFit { oldest, version }` moves to `store.rs`. One
"takes calls" from the SDK's `Topic`.

**Done 2026-12-24 (step 3, with B4):**
- `CopyRuntime.needs` (`Unset`: key, title, systems) and `.live` are judged by `Launch` / `takes_live` for every copy in
  the config, on or off. The plugin's `needs` are those that stop a copy that's on; a system's unfilled `system_config`
  is listed on the copy only, since it doesn't stop it. The page's `missing`, `copySetUp` and `systemReady` are gone.
- Health: `pluginHealth(…, copy)` takes a copy's light from the problems list by label; `queued > 20` is gone. Confirmed.
- `trunk_app::plugins::Takes`: which topics carry calls. The `voice` gap was true.
- `CopyId::label` / `parse`, `Config::drop_gone_copies` / `forget_plugin` and `PluginSetup::add_copy` (unique names) are
  the one each, exported to the page and the import.
- `store::Api` for plugins, interfaces and `--describe`; `apiWhy` is sent; `versions::newer` is the one update rule.
- Left: the Down rule's numbers (`queue.rs` in the SDK) stay one constant in the page, as exposing them adds SDK API.

### 3.3 The Delays page has its own resolver

`web/src/Delays.tsx:43–93` (`lists`, `covers`, `within`, `inEffect`) repeats
`trunk-pro/src/plugins/delay.rs:140–240`. It predates the range, but the range
rebuilt the one Delays table and the plugin page's call path
(`Plugins.tsx:798`) on it. B5. `covers` also strips `#N` with its own regex
beside `parseLabel`. **V**

Proposed: the pure rule moves to trunk-app and is exported through `rules.rs`;
the TypeScript goes.

**Done 2026-12-24 (step 3, with B5):** `trunk-app/src/delay.rs` has the rule and `Delays::in_effect`, exported as
`DelayRules`; the page's resolver is gone. A test checks what is said against every talkgroup's own delay, for ranges,
wildcards, All but lists and overlaps.

### 3.4 Site names: three records of where a name came from

- Talkgroup and radio rows carry `Origin` and merge by `merge_rows`
  (`trunk-core/src/trunk/names.rs`). Site names added `SiteNameFrom {User,
  Directory}` for neighbours (`config.rs:1700`), its "who wins" in TypeScript
  (`siteNames.ts:73`), and a string compare, `Site.radioReferenceName`, for
  recorded sites (`config.rs:1449`, `:1622`), its rule in Rust (`name_sites`).
  B7 follows. **V**
- The session keeps a second map of talkgroup origins stamped by a different
  rule than the store's (B8). **V**
- **Which of my sites is this RadioReference site?** Rust `site_name`
  (`radioreference.rs:739`) and TypeScript `siteHad`
  (`directoryImport.tsx:283`), with different rules (B11). **V** (Rust), **R**
- **Free site name**: `name_sites`' check, `Config::name_problem`, and the
  web's `freeSiteName` (B9). **R**
- **Two merges for talkgroups from elsewhere**: `merge_rows` renames and drops;
  the web's `mergeTalkgroups` only adds. "Update now" uses one, "Add sites…"
  the other, on the same linked system. **R**
- Hand copies: `clean` / `cleanName`, `mode` / `rrMode` (already differed; done in step 1),
  `numberSystems` / `assign_ids_of_systems`. **V** (mode), **R**
- `SiteNamed.index` identifies a site by position, display only. **R**

Proposed: one optional `Origin` on `Site` and `SiteName`, one "may this source
rename it" beside `merge_rows`, shares through `share::source`. One site
matcher and one free-name helper in trunk-app, exported to the import dialog.
`EngineCmd::Talkgroup` carries the row, origin included.

**Done 2026-12-24 (step 4, with B7, B9, B11, B12):**
- `Site.nameOrigin` and `SiteName.origin` are `Origin`s; `radioReferenceName`, `SiteNameFrom` and `from` are gone.
  `names::may_name` is the one rule, for sites, neighbours and `merge_rows`. Every path stamps it (B7): typing, the
  directory, RadioReference, a sites file, the Trunk Recorder import, a neighbour added. Shares: `share::source`.
- `sites::sites_listed` is the one matcher (B11): the directory's id, the address expected or heard, then a control channel
  the list marks. (Corrected in step 5: a site with none marked is matched by any of its frequencies in yours, so it
  isn't added twice; one with some marked never by its voice channels.)
- `Config::free_site_name` (B9): two sites given one name are "East", "East 2" (the second was skipped). An update edits the
  config first, then merges talkgroups.
- `asType` does every kind for every source (B12). A sites file's `a` frequencies are control channels, as the API's are.
- A system linked already gets no talkgroups from Add sites…: `merge_rows` has them. `mergeTalkgroups` stays for a system
  just added or just linked, and the directory's.
- `cleanName`, `numberSystems`, `smartnetBandplan`, `freeShortName`, `siteHad` deleted; `SiteNamed.site` is the `SiteId`.
- Left: a system's own name has no origin (shares send it without a source).

### 3.5 RadioReference at the edges

- `radioreference-updates.json` has its own static map, reader and writer
  (`radioreference.rs:172`) beside `saving::Kind` / `kept::write`; a deleted
  system's entry stays. Its retry is not `Backoff` (B10), where `share.rs` and
  the release check are. **V** (file, retry)
- **Asking every so often, sooner after no answer** has four forms: the
  release check (24 h, then 1 h; the retry is from this range), the time
  server (15 min, 2 min), the registry list (15 min, 60 s), and RadioReference
  (24 h, then 24 h). **V**
- **Systems by short name on the wire again**: `RadioReferenceUpdate`,
  `Preview` and `Channels` take `system: String` (`protocol.rs:1178`), and
  the status is keyed by short name though the kept map is keyed by id. After
  an unsaved rename, `rr.updates[sys.shortName]` finds nothing. The last
  review converted `SetSystemEnabled` for this. **V** (the commands), **R**
- **Failures stay off the problems list**: a linked system whose login expired
  fails daily into a log line and `Updated.error`, seen only in Setup;
  directory shares likewise. `BackupFailed` and `RetentionFailed` are problems.
  Whether these should be is your call. **V** (no `What` for either)
- **HTTP**: a ninth `ureq` agent (`radioreference.rs:443`) beside
  `directory.rs:42`, `licenses.rs:22`, `store.rs:265`, `iq_send.rs:66`,
  `corpus.rs:107` / `:196`, `access/cloudflare.rs:75`. Timeouts of 10, 15, 30,
  60, 300 s and none; `directory::share` and `licenses::post` are nearly one
  function. The pattern is older; the range added a copy. **R**
- **Waiting for an answer**: `ask` (`controller.ts:830`), `giveUpOn` (`:2082`,
  timer never cleared) and the new `answerTo` (`:2097`) with four more maps.
  **V**
- The find-by-System-ID flow is written twice in `RadioReference.tsx` (`:293`,
  `:494`), the Keep updated / Unlink block twice. **V** (find)
- In the browser, three fetchers for the directory (`siteNames.ts:134`,
  `controller.ts:2182`, `directoryImport.tsx:363`). **R**

**Done 2026-12-24 (step 5, with B10):** what was last taken is `Kind::RadioReference` in the store, by system id, pruned
as a config is applied and at start; a failure keeps the last success beside it. `backoff::Every` serves all four askers
(periods as they were; RadioReference's failures 5 min doubling to 6 h). The three commands and `updates` go by system id. One
problem, `updateFailing` (SDK `What`, with `Service`), at `info` after 3 failures, for RadioReference and shares, control access
only; `What::sort` is what makes two problems or episodes the same. `http.rs` is the one client; `radio/stream.rs` keeps its
own (per-read limits, no overall one). In the page: `ask` for every question, `trpApi.ts` for trunkrecorder.pro (the
browser build's license lookups and shares too), `rrLinks.ts`, `RrSystemPicker`, `RrLinked`. The scan save interval is
`saving::SCAN_MS`, exported to the browser build. Left: `ListenFilter.system` (public API), by decision; `sharing`'s
`status.share.error`, which everyone was already told. (Follow-up, 2026-12-24: `ListenFilter.system` is a system id now, and
`status.systemIds` maps an audio frame's number to one.)

Proposed: `trunk-pro/src/http.rs` (`agent(timeout)`, `get`, `post`, one error
wording). `Kind::RadioReference` in the store, and an `Every { every, retry: Backoff }`
in `backoff.rs` for all four askers. The three commands take a `SystemId`. `ask` as the
one waiter. One `RrSystemPicker`.

### 3.6 The wire

- `quit` is gone from `ToClient` (close code 4000 replaces it) and still
  listed at `architecture.md:2265` **V** and `docs/api/llms.txt:396` **R**.
  `updating.md` has no entry for close codes or the removed message **V**, nor
  for the additive `radioReference*`, `SourceStatus.downS` / `retryS`,
  `hello.startedAt`, `interfaces.apiOldest` / `apiFit`. **R**
- The README's Opus example sends the removed top-level `system` / `talkgroup`
  beside `filters` (`docs/api/README.md:1220`). **V**
- Close codes and frame types: `Closing` / `Frame` in Rust, `CLOSING` /
  `FRAME` in `client.js`, a table in the README, and no test comparing the
  sides. **R**
- Code 4003 `refused` is documented as how a client learns to sign in; the
  guard answers 401 before the upgrade, so a browser sees `lost`. **R**
- `client.js` re-implements the unit-name rules (`userUnitName`,
  `withUnitName`) that the dashboard now takes from wasm; #455 rewrote it by
  hand. It doesn't trim a row's unit where Rust does. `parseUnitAliases` and
  `units.ts`' `parseUnitsCsv` are one parser twice. **R**
- The live-audio header is written in `session.rs:230` and `opus_live.rs:83`.
  **V**

Proposed: fix the docs now. A test in `protocol_tests.rs` reading `client.js`
for `Closing` and `Frame`; one JSON table of unit-name cases read by the Rust
tests and `client.test.ts`.

**Done 2026-12-24 (step 1, docs only):** the removed `quit`, close codes, the Opus example, 4003 (confirmed: only
sent when access goes between the guard and the session), `updating.md`. `hello.startedAt`, `interfaces.apiOldest`
and `apiFit` are not in "The next release": v0.8.1 has them already. The tests and the rest are step 6's.

**Done 2026-12-24 (step 6):**
- `protocol_tests` compares client.js's `CLOSING`, `ClosedWhy` and `FRAME`, and the README's close-code table, with `Closing` and
  `Frame`; and every kind of problem with the README's tables, which lacked `callsUnreported` and `controlElsewhere`.
- `unit_names.json` beside `units.rs` is the cases of who a unit names file names; the Rust tests and `client.test.ts` read it. client.js
  read untrimmed rows, IDs past u32, lookarounds, back references and meaningless escapes differently: fixed. So were three of Rust's
  own: a regular expression with a space around it, a `$` that is no group's number, a range's name with `$1` in it.
- `parseUnitAliases` (client.js) is the dashboard's too. `Frame::audio` writes both kinds of audio's header. `socketUrl` is the
  address, `listenWants` the page's filter too, and the browser build's `hello.api` is `protocol::INTERFACE_API`, as the app's.
- What the API version covers is said truthfully (`INTERFACE_API`, publishing.md, the README): client.js's calls and the capabilities,
  not the messages nor `rec.on(<type>)`. It stays 1.
- Left: `a-b` is parsed in the SDK's `talkgroup_matches` and in `radios`. One helper would be new public SDK API.
  **Done 2026-12-24 (follow-up, the user's call):** `filter::range` in the SDK (0.25.0) is the one reading; `talkgroup_matches`, `check_talkgroup`,
  `radios` and the delays' `spans_of` go through it. What the check refuses (`+1-5`) no longer matches as a range.

### 3.7 Web leftovers

- **Figure colours** from hand-written thresholds beside `problems.gen.ts`:
  decoded % is 70/90 on the dashboard and 50/80 in the guide (`Onboarding.tsx:852`
  **V**), SNR 8/15 at three sites, bad frames 2/8 twice, decoding load, queue,
  disk days. Mostly older than the range. **R**
- Two free short names: `freeShortName` gives `dcfd-2`, `uniqueShortName`
  gives `dcfd2`. **V**
- A second `ago`, three `hex`, raw `toLocaleString()` dates at six sites;
  literal gain ranges in `Setup.tsx`; M4A bitrate with its own draft-and-blur.
  **R**
- CSS: literal px `font-size` lines went from 187 to 214. **R**
- `ui-style.md:194` names `trp.setupOpen`; the code uses `trp.setupCards`. **R**

**Done 2026-12-24 (step 6):**
- Colours: `levelOf(value, zone)` (in `charts.tsx`, which `Meter` uses too) with `ZONES` (`dash/data.ts`), from `problems.rs`' `THRESHOLDS`.
  Decoded % is where `controlPoor` warns and errs (over 10 and 30 % lost), so the dashboard's 90/70 stayed; the guide's 80/50 and the
  survey's 50 moved to it. SNR, bad frames, decoding load, queue and disk days have no problem of their own: their numbers are as
  they were, in the recorder's table; the log's minute summary reads the same 80 and 50. A web test finds a pair of lines written in a page.
- Formatters: one `ago`, one `hex` ("—" for none, where the survey said "?"), dates by `dateAt`; a test finds bare ones.
- Gain ranges are `SourceInfo::gain_db`: Setup's sliders, the gain tuner's top and an RTL-SDR's check read it. RTL-SDR's slider now
  ends at 50, as its check did (the nearest step is used). A USRP's and a bladeRF's are the usual models', so a config isn't held to them.
- The M4A bitrate is a `NumberInput`, limited to its range. `--fs-label` is Setup's alone; six sizes for every page are on `:root`, and the 46
  lines with px sizes added in the range use them (one moved: 17 to 18 px). Short names were done in step 4.
- Left: the Delays slider's 0–60 min is its span, not a limit (the box takes more, and so does the recorder), so it isn't in `limits.rs`. A
  HackRF's and an Airspy's gain steps in Setup are still typed there; they agree with `gain.rs`. No test of a kind's name added in the range
  asks what the kind table answers: the only ones narrow a source's type in its own editor. px sizes older than the range.

## 4. The last tracker's fixes, spot-checked

All hold at HEAD, with no new code around them **R**: trouble events come only
from `MonitorEvent::edge`; `SetSystemEnabled` takes a `SystemId`;
`SoFar::could_hold` is the only prediction; `panics::Resets` is the only
counter and the new finder uses it; tone sameness and bridging live in
`dsp::inband`. Not checked: `CallCopy.source_id`, and whether every call list
pages through `callPages.ts`.

## 5. Docs

`architecture.md` has no mention of RadioReference, `siteNames`, `merge_rows`
or `history_owner` (done in step 4: §10.2, §10.7, §15); §15 has no row for `identify.rs`, `finder.rs`, `found.rs`
or `floor.rs`; §8.1 (data folder is per label), §8.2, §8.4 (`settle`,
`renew`), §8.8 (`add_copy`) are behind. `retired.rs`'s header says "There are
no migrations" beside `MOVED`. `settings.save` is documented as needing one
copy; the host has no such check. **R**

Shims that could go (beta, no legacy): `SavedRules` in `archive.rs:71` (tickets
before v0.2.4), the old `trp.setupOpen` key removal, the `plugins/manage`
redirect. **R**

**Done 2026-12-24:** §15 and §8 in steps 2 to 5, `retired.rs`'s header and `settings.save` in step 3, with `SavedRules`; `ui-style.md` in
step 6, with the other two shims and `importUrl`'s `#import=sys_…` links, which the directory made only from 21 to 24 October, before a
recorder read them.

## 6. Suggested order

1. **Bugs that lose or mislabel data**: B6, B8, B7, B9, B10, B13, and the docs
   of 3.6 (an hour).
2. **Found signals** (3.1 with B1, B2, B3): one `Ours` path, rules exported
   through wasm.
3. **Plugin copies** (3.2 with B4) and the **delay resolver** (3.3 with B5):
   per-copy verdicts on `CopyRuntime`, `delay.rs`'s rule in trunk-app.
4. **Site names** (3.4 with B11, B12): `Origin` on sites. This changes the
   config's shape (`radioReferenceName`, `from`), so it is the one to decide
   before a release carries the current shape further.
5. **RadioReference edges and `http.rs`** (3.5).
6. **Wire tests** (3.6) and **web leftovers** (3.7).

## 7. Outcome

By what the six steps' notes and the code at the end say. Nothing here was heard on the air: the tests are on cases and replays.

| Finding | Outcome |
|---|---|
| B1 to B3 (found signals) | Done, step 2 |
| B4, B5 (Needs setup, delays) | Done, step 3 |
| B6, B8, B13 (held failures, Ignore, guessed control channels) | Done, step 1 |
| B7, B9, B11, B12 (site names, RadioReference updates, imports) | Done, step 4; B11's matcher corrected in step 5 |
| B10 (a failed update waits a day) | Done, step 5 |
| Older and smaller ones of §2 | Done, step 1 |
| 1. Access | No leak found, nothing to change. The convention on `radioReferenceFound` / `Done` / `System` / `Preview` stands |
| 3.1 Found signals | Done. Left: two carrier meters (different questions, each says why); `find_peaks`' own local floor |
| 3.2 Plugin copies | Done. Left: the Down rule's numbers, a constant in the page (sharing them adds SDK API) |
| 3.3 Delays | Done. Also, step 6: a `delayS` too long for a wait is none, where it crashed |
| 3.4 Site names | Done. Left: a system's own name has no origin |
| 3.5 RadioReference | Done. Left: `radio/stream.rs`' own HTTP agent (its limits are per read); `ListenFilter.system` by short name (public API; follow-up, 2026-12-24: by system id now); `sharing`'s `share.error`, seen by everyone as before |
| 3.6 The wire | Done. The `a-b` range, left then, is `filter::range` since the follow-up (SDK 0.25.0) |
| 3.7 Web leftovers | Done. Left: the Delays slider's span, a HackRF's and an Airspy's gain steps, px font sizes and kind-name tests older than the range |
| 4. The last tracker | Held. Not checked then or since: `CallCopy.source_id`; whether every call list pages through `callPages.ts` |
| 5. Docs and shims | Done |

What keeps it so: tests that compare the two sides (close codes, frames, problems, unit names, delays, thresholds, source kinds), and
tests that fail when a page writes its own signal distance, pair of colour lines or date format.
