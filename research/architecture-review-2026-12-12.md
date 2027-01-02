# Architecture review, 2026-12-12

Reviewed at main `45fb95e4`, 73 merges and about 27,000 added lines after the
last review's fixes landed (`c8a59536`, PR #318; tracker
`architecture-review-2026-11-29.md`). About 30 of the merges were contributor
PRs. The question: did the range bring architectural regressions or
duplication, looked at as a whole and not PR by PR.

Nine read-only reviewers: radio drivers, TETRA and the other protocols, the
engine's call lifecycle, tones, the app layer (session, config, stats,
problems, events), plugins and SDK, server and access, the web, and one
tracing six concepts end to end. Nothing was built, run or changed.

How to read the marks:

- **V**: I read the cited code myself and the claim holds (by reading; no
  failing run backs any of these).
- **R**: a reviewer reported it; not re-checked. Confirm before fixing.
- Open items of the November 29 tracker are repeated only where the range
  built more on them.

## Verdict

The mechanisms held. Every driver still reads through `sdr::pump` with the
`Silence` classes and `Source::gain()`. `CallManager::heard` is still the one
voice-to-call rule and `Session::lost` the one exit for a lost call. Every new
config edit goes through `accept` and `commit_config`. `About::of` and
`may_take` still gate what a plugin is sent. `trunk_app::problems` is still
the one judge of health. New commands, fields and routes take their audience
from `Command::needs`, `audience` and the `access::view` macros. The fate
vocabulary stayed one SDK table (`CopyFate` joined it), `recordTalkgroups` is
the SDK `Talkgroups`, 16-bit samples are one `I16Scale`, and TETRA took one
row in the kind table and the shared Viterbi and CRC. No back-compat shim or
migration was added.

The new duplication sits at the edges of those mechanisms, in eight themes,
most costly first:

1. **The event feed is a second model of the same troubles.** The Events page
   (#340) built episodes, levels and identity on `MonitorEvent`, beside the
   problems list, and "going on" is now answered twice.
2. **Identity by run index or by name came back in the new features**: a
   stored call copy's radio, the Record switch, plugin alerts, control events,
   the tones ▶ button.
3. **TETRA is clean in the middle and bolted on at the edges**: its own call
   hold timer, two answers to what identifies a site, a missing codec told
   outside the problems list, and about twenty hand-kept sites beyond the
   kind table.
4. **Tone thresholds are answered at two layers.** Five PRs each added a rule
   where they touched; "same tone", "bridge a gap" and "too short to be a
   tone" each have two or three definitions with different numbers.
5. **Multi-site saving predicts its own verdict three ways**, and panic
   recovery has five reset sites with four behaviours.
6. **Radio edges**: the 16-bit clipping rule and SoapyRemote's `remote=` are
   each written twice with different results; `Takes` is used by one driver;
   sample formats cost a method per consumer.
7. **"Which talkgroups" still has a second shape** in delay rules.
8. **Hand-kept TypeScript copies with no test**, and the browser judging
   health in three new places.

Two access leaks and eight bugs were found on the way (sections 1 and 2).

## 1. Privacy and access

- [x] **V** SoapyRemote servers found on the LAN go to View and anonymous
  connections. #352 adds `j["servers"]` (each server's host name and
  `ip:port`) to the SoapySDR listing (`trunk-pro/src/radio/soapy.rs:424`);
  `ToClient::Radios` is audience Everyone
  (`trunk-app/src/protocol.rs:699-704`). The last review withheld the
  recorder's own LAN URLs from View; other machines' now go out. Fix:
  `Radios` as `Out::Split` with an `access::view::listen_radios` (no
  `servers`, device `args`, `searchPaths`), or Control only. S. **Done: `radios` is control access's alone (`ToClient::audience`), as no View page reads it (the web reads it only in Setup, Onboarding, the Survey and the Control-only advice note); the greeting test checks a listen-only greeting has none.**
- [x] **V** Events still name machine paths to View. `listen_host` strips a
  folder's `path`, `detail`, `fix` and a disk's `path`, `mount`
  (`trunk-pro/src/access/view.rs:61-63`), but `FolderUnwritable`,
  `FolderWritable` and `DiskLow` carry the same facts to everyone
  (`trunk-app/src/stats/events.rs:111-125`), and the greeting replays recent
  events. Older than the range; the Events page shows them. Fix: one
  allow-list for `host` and events (`listen_event`). S. **Done: `MonitorEvent` is `Out::Split` with `access::view::listen_event`, which withholds a folder event's `path`, `detail`, `fix` by the same `FOLDER_WITHHELD` list `listen_host` uses, live and in the greeting's replay (tested); `DiskLow`'s `path` is the disk's name, which `host` already sends View, so it was no leak.**

## 2. Bugs found on the way

- [x] **V** A stored call copy names its radio by this run's index.
  `CallCopy.source: usize` (SDK `protocol.rs:361-362`, filled at
  `trunk-core/src/trunk/multisite.rs:264`) is kept in the call's record, and
  the dashboard resolves it against today's sources
  (`web/src/dash/CallQuality.tsx:16-21`, `x.index === index`). After Setup's
  list is reordered, older calls show the wrong radio. `DroppedCall.source`,
  beside it, is a `SourceId`. #341. Fix: `source_id`, filled by the session. **Done: `CallCopy.source_id` (SDK 0.23.0) filled by the engine from `SourceConfig::id` (the engine now carries each source's id, so no index→id step is needed later); `CallQuality.tsx` resolves by id, else "A radio not in Setup now"; old rows read 0.**
- [x] **V** No clipping is shown for a 16-bit SpyServer stream with digital
  gain over 1. The meter counts `m / full >= 0.99` with `full` scaled by the
  gain (`trunk-app/src/stats/meter.rs:92`, `iq16.rs:42`), which an i16 can
  never reach; the survey counts at the rail (`trunk-core/src/survey.rs:1819`).
  #388. Fix: one `I16Scale::clips`. **Done: `I16Scale::clips` (at either rail of the held bits, as 8-bit at 0 and 255; gain ignored) used by the meter and the survey; tested with a SpyServer gain of 3.98.**
- [x] **V** `Problem.level` is read strictly (SDK `problem.rs:169`), not by
  `Level::told`. A level a newer recorder adds makes an older plugin skip the
  whole `status` message: the case SDK 0.20.0 was for. **Done: `#[serde(deserialize_with = "Level::told")]`; a `status` with an unknown level reads (test).**
- [x] **V** A signal with tones at 100–300 Hz or 3500–4000 Hz is accepted
  (`trunk-app/src/config.rs:1196`) but the audio detector only hears
  300–3500 Hz (`trunk-core/src/dsp/inband/audio.rs:35`), so it can match only
  from Phase 2 tone frames, or never. **Done: `dsp::inband::{AUDIO_TONE_HZ, FRAME_TONE_HZ, ToneReach}`; the audio detector's band and `SignalDef::problem` read them; frame-only tones are taken and `tolerance_note` (wasm `signalNote`) says so; tones nothing can hear are refused.**
- [x] **V** Plugins get a control channel's decode rate per clock second
  (`trunk-app/src/session.rs:1969`), the measure #345 replaced everywhere
  else because a quiet Capacity Plus or LTR site reads near zero. **Done: plugins get the session's last `decode_rate` judgement (over the air); one `problems::on_air_rate` for all four sites.**
- [x] **V** A conventional system records by `can_decrypt: keys.is_some()`
  (`conventional.rs:972`), a trunked one by `keys` non-empty
  (`engine.rs:273`): with an empty keyring they differ. Older; #400 added a
  field to both builders by hand. **Done: `CallRules` holds `SystemConfig::policy()` (non-empty keyring is the rule); empty-keyring test.**
- [x] **R** "Going on" sticks. A site switched off is skipped
  (`stats/mod.rs:744`) and Stop drops the session's `Stats`, so an open
  `ControlLost` or source episode is never ended in the feed. **Done: every list end is an edge: a site off or a radio released drops out of the judged list and its told problems end (`problems::List::set`, `stats/mod.rs:730`); `Stats::stop` (`stats/mod.rs:763`), called from `Session::finish` (`session.rs:1545`), ends the rest at Stop; and "going on" in the browser also needs the problem on the list now (`Events.tsx:159`). Tests `a_released_radios_site_ends_its_problem_and_raises_none`, `a_switched_off_systems_sites_end_their_problems_and_raise_none`. (An engine panic still clears the out queue, so an end can be lost there; the list check keeps the row from showing going on.)**
- [x] **R** With `dropDuplicateCalls` off, a later copy that an earlier saved
  one fully holds is still marked `Duplicate` and not saved: `save_copies`
  asks `self.recent.holding` unconditionally (`engine.rs:3002`). Older. **Done: confirmed; `save_copies` asks `Recent` only with duplicates dropped; test `duplicates_kept_save_a_copy_another_call_holds`.**
- [x] **R** A panic while opening a pre-roll channel leaves the call
  "recording" with no channel (`engine.rs:1339-1342`), is not counted against
  `RESETS`, and can repeat on every grant. **Done: `open_channel` returns `Err(NotRecorded::DecoderFailed)` (SDK 0.23.0) after a pre-roll panic and `take_recorder` opens the channel before it takes a recorder, so the call is not recorded; the panic counts in the frequency's `panics::Resets` (`SourceRx::resets`, by site and frequency, kept across grants), and a frequency left off refuses later grants with the same reason and is in `Status::left_off` (test `a_panic_opening_a_voice_channel_leaves_its_call_unrecorded_and_counts`).**
- [x] **R** A TETRA neighbour added from the survey takes a Network lock the
  engine enforces and Setup cannot show or clear (theme 3). **Done: confirmed; one `site_fields(Tetra)` (MCC, network, colour code, location area) feeds both the kind table and the lock check, so Setup's lock offers MCC, Network and Site (web test `siteLock.test.tsx`).**
- [x] **R** The browser keeps one 1500-event list where the recorder keeps
  two rings (500 heard, 1000 other): a burst of heard events pushes out
  troubles the recorder still has (`web/src/controller.ts` `EVENTS_KEPT`). **Done: two rings from a generated constant: `stats/events.rs` writes `web/src/events.gen.ts` (`EVENTS_KEPT { heard: 500, rest: 1000 }`, `HEARD_KINDS`), and `withEvent` (`controller.ts:484`) keeps each; test that heard events do not push out the rest (web and `new_radios_dont_push_out_troubles`).**
- [x] **R** Small: `hello.computer` runs `scutil` on every WebSocket greeting
  (`server.rs:1347`); `storage.siteActivity` is read from the run's config
  but counted live, so no restart banner; `Rf.tsx:552` warns at 1 ppm where
  the recorder's line is 2; a one-radio IQ capture keeps `receiveOn` naming
  sources the capture's config no longer has
  (`trunk-pro/src/iq_capture.rs:597-613`; keeping what the radio reaches is
  by design). **Done: `computer_name` asked once (`OnceLock`); `siteActivity` kept from the run in `live_parts` (restart banner, test); `Rf.tsx` reads `THRESHOLDS.ppmOff` (2, generated); `one_radio` pins what it keeps to the captured radio only (test).**
- [x] **V** (Found after the review.) `storage.lowWrite` and most other storage settings are read once, when
  the app starts (`Db::from_settings`, `statstore::Store::start`, the store's writer for `retentionDays`), but
  Setup → Data showed a change as if in force and nothing said it waited. **Done: decided to say it, not apply
  it live. `Ctx::opened_storage` keeps the settings the store opened with; `StorageSettings::waits_for_app_start`
  is the one rule for which of the config's differ (`backend`, `url` for PostgreSQL, `lowWrite`, `radioIndex`,
  `talkgroupIndex`, `commitSeconds`, `retentionDays`, `statsDays`; the registry's limits are live and
  `siteActivity` waits for the next recording Start); `Ctx::restart_check` sends them in `state.appRestart`
  beside `restartNeeded`, and the Data tab marks each **Next app start** (Low-write's figures headed "From: Next
  app start"). `/api/v1/storage` and the backfill read the opened settings. Tests: config, server, web
  `dataRestart.test.tsx`.**

## 3. Themes

### 3.1 Events are a second model of the same troubles

- [x] **V** `MonitorEvent` has its own kinds, its own level scale
  (`"info" | "warn" | "bad" | "ok"`, `stats/events.rs:199`) and, new in #340,
  its own identity: `episode()` builds strings by hand
  (`events.rs:228-249`): `control/{system}/{site}` from names,
  `source/{id}`, `plugin/{id}`, `folder/{name}`, `"spool"`, `"clock"`,
  `problem/{about json}/{kind}`. The last arm is the SDK `About` restated. **Done: the level is the SDK `Level` (`MonitorEvent::level`); the episode key is `(About, Discriminant<What>)` (`stats/events.rs:221`), no strings; test `episodes_are_by_what_its_about_and_its_kind` (a renamed site goes on).**
- [x] **V** Problem edges are translated into separate event kinds in two
  places (`stats/mod.rs:739-780`: `ControlLost` about `Site(id)` becomes
  `ControlLost { system: short_name, site: site_name }`;
  `trunk-pro/src/monitor.rs:306-321`), and five emitters keep their own edge
  state for troubles that are also problems (**R**: `folder.rs:249,260`,
  `clock.rs:320-322`, `monitor.rs:64,249`, `plugins/manage.rs:677-684`). **Done: one event per edge, `MonitorEvent::Problem`/`ProblemGone` carrying the `Problem` (`MonitorEvent::edge`, `stats/events.rs:131`), from each list in one place: `Stats::tell` (`stats/mod.rs:735`) and the monitor thread (`trunk-pro/src/monitor.rs:209`). The five emitters lost their edge state: `folder.rs` (no `Tell`), `clock.rs` (`look` gives only `ClockStep`), `monitor.rs` (`Probes`, `SpoolRemoved`), `platform.rs` (`Transition` gone), `plugins/manage.rs` (no health event). Old kinds removed (CHANGELOG maps each).**
- [x] **V** The Events page filters a system's events by
  `e.system === shortName` (`web/src/dash/Events.tsx:219,256`); problem
  events carry no `system`, so a system's own problems are not on its page. **Done: a problem event is placed and filtered by its `About` resolved against the config by id (`systemOfAbout`, `web/src/dash/data.ts:292`; `eventSystem`, `Events.tsx:114`; `problemAt`, `Events.tsx:77`); the events it carries (`system`, `site`, `title`, `device`, `stats::Named`) are words only. Test: a site's problem named by an old system name shows on its system's page and not the other's.**
- [x] **R** The session's own problem kinds (`ppmOff`, `rateOff`,
  `fullScale`, `controlPoor`, `underUsual`) raise no events, so "Going on N"
  misses them while the lights show them. **Done: every problem on a list is an edge, whatever its kind; "Going on" is the list's warnings and errors (`troubles`, `Events.tsx`). Test "Going on" counts the list (a suggestion is not trouble).**
- [x] **V** Two lasting conditions are told outside the list. TETRA's missing
  speech codec is a log line and a `platform.tetraCodec` field that Setup
  alone reads (`runtime.rs:767-770`, `monitor.rs:135-142`,
  `web/src/Setup.tsx:2955-2965`); `problems.rs` has no codec problem, the
  pattern the last review removed for M4A (`NoEncoder`). **R**: a channel or
  site left off after three panic resets is only `Event::Reset`, a log line
  (`session.rs:2131-2135`). **Done: `What::NoCodec` about each TETRA system that's on, judged by the host judge from `tetraCodec` (`problems.rs` `HostFacts::needs_codec`); Setup and the waiting list read the problem; the start-up log line is gone. A site or conventional channel left off after its resets is `Status::left_off` (`engine.rs` `LeftOff`) → `What::DecoderStopped { hz }` about the site or the system. Tests in `problems.rs`, `a_site_left_off_after_its_panics_is_in_the_status`, `tetraCodec.test.tsx`.**
- [x] **R** Adding a problem that also gets an event touches nine places
  (the `What`, the judge, a `MonitorEvent` variant, a translator, `level()`,
  `episode()`, the TS union, three `Events.tsx` switches, `problemText`). **Done: a new problem is its `What`, its judge and its `problemText` (and the TS union, checked by `the_event_and_problem_kinds_in_protocol_ts_are_the_recorders`); its events, level, episode and rendering come with it.**

**One mechanism:** a trouble event is an edge of the problems list, carrying
the `Problem` (its `About`, `What`, SDK `Level`). The episode key is
`(About, kind)`. "Going on" is the list; the feed is history. One-offs keep
their own kinds (`tgFirstSeen`, `alert`, `clockStep`, `spoolFull`, link
up/down). The legacy kinds stay only as far as Trunk Monitor reads them. L.

### 3.2 Identity by index or name came back

- [x] **V** `CallCopy.source` is the run's index (bug above). **Done: `source_id` (section 2).**
- [x] **V** `Command::SetSystemEnabled { system: String }`
  (`trunk-app/src/protocol.rs:851`), matched by short name in its own loop
  (`trunk-pro/src/server.rs:1834-1850`), while `ReleaseRadio` beside it takes
  a `SourceId` and the session takes a `SystemId`. #305. **R**: "a system is
  off" is also held three ways (`System.enabled`, `Conventional.disabled`,
  `Listening::Off`), and `Ctx::live_systems` patches the run's config beside
  `Config::live_parts` (`runtime.rs:499-524`). **Done: `SetSystemEnabled { system: SystemId }`, handled by `Ctx::switch_system` beside `live_systems`, both on `Config::system_enabled` / `system_enabled_mut`; conventional reads the engine's `System.enabled` (its `disabled` set is gone); `Listening::Off` is a site's control channel stopped, not a switch, so it stays; `enabled` stays out of `live_parts` (live only where the engine took it), said in its comment.**
- [x] **R** SDK `Alert` (#383) names its system by `short_name` only
  (SDK `protocol.rs:1581-1588`) and is copied field by field into
  `MonitorEvent::Alert` (`stats/events.rs:155-175`). **Done: `Alert.system_id` replaces `short_name`, the SDK type is camelCase and flattened into `MonitorEvent::Alert { plugin, system, alert }`; the host resolves the id (`Shared::alert`), one the run lacks read as none and the alert kept.**
- [x] **V** Control events and their episodes go by short name and site name
  (3.1); renaming a site mid-episode splits it. **Done: a site's control trouble is its `controlLost` problem about `About::Site(id)`; the episode is by that id (3.1).**
- [x] **R** Tones ▶ finds "the call it was heard on" in the browser by
  matching display text over the last 10 calls
  (`web/src/dash/Tones.tsx:40-46`). The recorder knows the call when it tells
  the pattern (`TonePatternEvent.call_num`) but `PatternSeen` keeps only
  `{t, tg, pattern}` (`trunk-app/src/stats/radio.rs:389-395`). #381. **Done: `PatternSeen.path` filled when its call is saved (`Registry::call_saved`, kept across restarts as `tone_paths` changes), the row's `callPath`, and ▶ fetches it by `CallsQuery.path`; `heardOn` deleted.**
- [x] **R** Browser `SiteStatus` has no id or key, so `dashSystems` matches
  status to config by name and rebuilds series keys in JS
  (`web/src/dash/data.ts:18-22,112-127`). Mostly older; touched in range. **Done: status systems carry `id`, `key`, sites `siteId`, `key`; `dashSystems` matches by id and reads sent keys, else `Config::series_keys` through wasm; `siteKey` and `K.ch` deleted (not one type with `SiteScope`: the browser's status is camelCase and live, the SDK's snake_case); `keyPart` stays for plugin series (`K.plg`).**
- [x] **V** A second gate predicate: `may_know` for problems
  (`trunk-pro/src/plugins/host.rs:761-774`) passes a problem about a site the
  run doesn't have, where `known` sends nothing. Two types are named `About`
  (SDK `problem.rs:18`, `plugins/delay.rs:51`). Fix: an `About::problem`
  constructor, then `known` and `may_take`. S. **Done: the gate's type is `Subject` (`Subject::problem`), `known` also refuses a site the run doesn't have, `may_know` deleted.**

**One mechanism:** ids on every new wire field (`source_id`, `system_id`,
`site_id`), `SetSystemEnabled { system: SystemId }`, the call's path on the
tones row. Possibly the id newtypes in the SDK (`serde(transparent)`), so the
wire types stop carrying bare `u32`. S each; M for the newtypes.

### 3.3 TETRA: clean in the middle, bolted on at the edges

Held: `ControlChannel` with `CarrierPlan::Hunt` (one main carrier, so
`Watched` rightly doesn't apply), `VoiceSpec::for_channel`, `Voice::Tetra`
into `CallManager`, `KindInfo`, `bits::viterbi` and `bits::crc` shared with
NXDN, the survey probe reusing `cell::Carrier` and `site_identity()`.

- [x] **V** Its own call hold and refresh: `HOLD_S = 8.0`, and `follow` makes
  up an `Update` message a second for each call
  (`trunk-core/src/tetra/site.rs:20-22,268-272`), beside the general
  `repeats_grants` / `hold_repeats` that DMR Tier III and LTR use (**R**:
  `control.rs:209-214`, `calls.rs:725-790`). The made-up messages reach the
  log and plugins. Fix: `repeats_grants() = true`. M. **Done: TETRA `repeats_grants() = true` with `repeat_s() = 5 s` (new trait method seeding `CallManager::held_s`); late entry told as an update; the AACH marker and PDUs by identifier reach the engine as `Step::heard` → `CallManager::heard_of` (general, no message); `HOLD_S`/`REFRESH_S` gone (the site forgets an identifier after 60 s).**
- [x] **V** What identifies a TETRA site is answered twice:
  `site_fields(Tetra) = [Site]` (`identity.rs:105`, which feeds `KindInfo`,
  `systemKinds.gen.ts` and Setup's lock) and
  `identity_fields = [Network, ColorCode, Site]` (`control.rs:581`, which the
  lock check uses). Every other kind returns `site_fields` or a subset. S. **Done: `site_fields(Tetra) = [Mcc, Network, ColorCode, Site]` (new `IdField::Mcc`, SDK `SiteIdentity.mcc`, so two networks with one MNC in different countries differ) and `Tetra::identity_fields` returns it.**
- [x] **V** The web maps a neighbour's P25-shaped address for TETRA by kind
  string: `if (type === "tetra") return { network: a.sysId, site: a.site }`
  (`web/src/config.ts:637`). Fix: the recorder sends a neighbour's address as
  an `Identity`, as it does a site's own. M. **Done: each protocol puts a neighbour's address on its message (`Message::neighbour`, an `Identity`); `AdjacentSite` is `{ identity, freqHz }`; the web shows it by `siteAddress(id, type)` from the kind table and adds it with the announcing system's kind (`adjacentIdentity` and `siteText` gone); the survey monitor says its `kind`.**
- [ ] **V** The missing codec is outside the problems list (3.1).
- [x] **R** Private copies: the ETSI fixed-point operators
  (`tetra/acelp.rs:85-130` vs `mbe/fixed.rs:49-190`); the convolutional
  encode loop four times and "re-encode and count" twice
  (`nxdn/fec.rs:76-84,113-115`, `tetra/fec.rs:105-111`,
  `tetra/speech.rs:105-107,133-138`); a private CRC (`tetra/speech.rs:41`). **Done: confirmed; `crate::basicop` (both vocoders, bit-identical on 20,000 random frames each), `bits::conv_encode` and `bits::corrected` beside `bits::viterbi` (NXDN and TETRA decoders identical on 3,000 noisy blocks each), and TETRA speech's CRC is `bits::crc` of the bits last first.**
- [x] **R** About twenty sites beyond the kind table: survey `Kind` and
  `Receivers` (`survey.rs:221-237,577-603`), sitecheck
  (`sitecheck.rs:115,153,158,168`), a Voice-to-label table
  (`session.rs:2245-2254`), `VoiceReport.acelp` as a field per codec, five
  hand TS unions (`protocol.ts:325,1348,1350,1611`, `data.ts:86`),
  `CODECS` (`data.ts:32`), a third per-kind "Add" block
  (`web/src/Survey.tsx:189-221`). The survey and site-check words were a
  "left" item on 11-29; TETRA paid for it.
  **Done: survey `Kind::system()` maps a kind to its `SystemKind` (used by
  `Receivers::of`, the site check, Survey's one Add block), `Kind::label()` is
  sent as the candidate's `label`; `VoiceMode::label` replaces the call log's
  table; the TS unions are named types checked against Rust, `CODECS` is
  generated; `formatMhz` in data.ts. Left: sitecheck `quality`'s list (a
  per-kind judgement, not a name), DMR's control/conventional split in
  `decodes_as`, and `VoiceReport.acelp` (a map would break the SDK rule that an
  unknown codec key still reads).**
- [x] **R** Also in protocols: LTR's new carrier-key detector repeats EDACS's
  (`ltr/mod.rs:300-370` vs `edacs/site.rs:150-160`); LTR's `locked_s`
  overlaps `quiet_s` (`control.rs:198,206,993,997`); Harris Phase 1 has its
  own repeat suppression (`p25/alias.rs:110,150,170`) beside
  `UnitAliases::learn`; the tool raster loop is copied a third time
  (`tetratool.rs:67-70`).
  **Done: `locked_s` folded into `quiet_s` (LTR's lock was already kept by
  its `quiet_s`, so the trait method and its 30 s override are gone; a site
  that never decoded is now lost after 2 s, as any quiet kind); Harris
  `harris_told` removed (the engine's `UnitAliases::learn` already says only
  what's new); `toolkit::Capture::raster` for dmrscan / nxdnscan / tetrascan;
  `paths::tetra_codec` the one way a command finds the codec tables (serve,
  replay, the vocoder tool); `tetra::cell::Counts::blocks` the one good/bad
  (site counts and survey); `tetra::MODULATION` for the "π/4-DQPSK" literal.
  Not done: the LTR and EDACS carrier detectors are different operations
  (EDACS: per-block mean power, a floor creeping up ×1.0005 a block, KEY/UNKEY
  hysteresis on a level; LTR: a 5 ms meter per sample, a floor rising 1 dB/s
  after a settle, one threshold, run history for bursts), so no shared helper.**

### 3.4 Tone thresholds at two layers

Held: one front end (`AudioTones` → `ToneSeg` → `pattern::patterns`), Morse
on the same segments, one matcher (`Signal::matches_heard`), one player,
labels through wasm.

- [x] **R** "Same tone" is 1 % (an unnamed literal, `audio.rs:178`), 0.6 %
  with 10 % strays (`audio.rs:50,54`) and 2 % (`pattern.rs:117`). "Bridge a
  gap" is one level-gated block in the detector (`audio.rs:182-205`, #375),
  then any gap up to 21 ms or 100 ms with no level test in `singles`
  (`pattern.rs:283`), which re-merges what the detector split. "Too short" is
  60 ms and a spectral test under 0.3 s in the detector
  (`audio.rs:46,64-70`), then 0.15 s and 0.1 s by length in the pattern layer
  (`pattern.rs:141-142`). **Done: confirmed; `dsp::inband` names them once: `AUDIO_APART` / `audio_same` (the detector's block test is half of it, `BLOCK_ALIKE`), `bridges` (`BRIDGE_S`, `LONG_BRIDGE_S`), `MIN_TONE_S` (the detector's `MIN_TONE_BLOCKS` from it), `LONE_BEEP_S`, `LONE_KEY_S`. `AudioTones::tell` joins its own tones across what `bridges`, level-gated by the system's steadiness; `pattern::singles` bridges only frame tones. `STEADY_HZ`/`STRAY` stay the detector's own (how steady a run's readings are, not whether two tones are one), as does the 0.3 s speech test (`SHORT_BLOCKS`), which the pattern layer's lone-beep length does not repeat. Tests `a_tone_is_one_across_what_bridges`, `one_tone_or_two_by_origin`; `tool tones --patterns` over 3,599 saved calls (1,776 with tones): no pattern moved.**
- [x] **V** Pitch bounds three ways (bug above); **R** a frame tone's
  tolerance two ways (`tables.rs:84-86` vs `:92-94`), retyped as prose in
  three places. **Done: the pitch bounds are one named pair now (section 2); `tables::tolerance` (`AUDIO_TOL`, `FRAME_TOL`) is the one tolerance and `fits` asks it, so code naming and signal matching agree; `tolerance_note` prints the figures from the constants and the config/protocol.ts comments point to it (the user docs keep the figures, as documentation).**
- [x] **R** `InBandSpec` is built by hand at `engine.rs:1368` and
  `conventional.rs:1609`, and `tone_steady_db` is carried twice in
  conventional. The same shape as the `VoiceSpec::for_channel` fix. S. **Done: confirmed; `SystemConfig::decoding` is the one `Decoding` builder (trunked `Trunk::host`, conventional `open`), `Decoding::inband(analog, subaudible)` the one `InBandSpec` builder (trunked `take_recorder`, conventional `slot_heard` from the open channel's kept `Decoding`); `CallRules` holds the system instead of copies of its keys, taps and steadiness (test `a_calls_inband_spec_is_its_channels_decoding`).**
- [x] **R** Pattern kind is hand-encoded in about eight places, Rust to web
  (older). A `KindInfo`-style table would close it. M. **Done: confirmed; `PatternKind` is the SDK's (0.23.0, `Other` for a newer name), re-exported by `dsp::inband::pattern`; `TonePattern.pattern`, `SignalDef.pattern`, the tones log (`stats/radio.rs`) and the wasm bridge (`toneSteps` reads the SDK `TonePattern`, no private `Spec`) take it typed, no `from_name`. `pattern::info` is the table (label, usual lengths): `describe` and `steps` read it, and `web/src/patternKinds.gen.ts` (test `the_webs_pattern_kinds_are_these`) gives Setup's "if empty" lengths; protocol.ts's `TonePatternKind` is checked against `PatternKind::ALL` (`the_fates_protocol_ts_names_are_the_recorders`). Setup's kind menu (DTMF and KNOX apart, its own words) stays the form's.**

**One mechanism:** the detector owns bridging and sameness for audio tones
through named tolerances in `dsp::inband`; the pattern layer bridges only
frame tones. One `TONE_HZ` that the config check reads. M.

### 3.5 Multi-site saving and panic recovery

Held: `CopyFate` decided once in `multisite::pick`; `Core::save` one path for
trunked and conventional; `Unclaimed` one implementation; moved-call rules
composed once in `CallManager::grant`.

- [x] **R** "May this copy hold that one" is `Kept::holds`
  (`multisite.rs:143-155`) and three predictors with their own windows:
  `waits_for` (`:325-328`), `may_hold` (`:335-342`, #401), `behind`
  (`:552-558`, #353), plus `Recent`'s `2 * TWIN_WINDOW_S` (`:171`). Fix: one
  span-level `could_hold` beside `holds`. M. **Done: `SoFar::could_hold` (a copy ended or going, as far as heard, with `Kept::holds`' slacks) is the one prediction; `Waiting::waits_for` asks it both ways (`may_hold` deleted), for copies going and for copies of other waiting calls (now weighed by their final spans). `behind` is not a hold prediction but the start order (next item); `Recent`'s window is retention, now written as `could_hold`'s slack plus a twin window's margin (same figure).**
- [x] **R** Start order is enforced in `MultiSite::ready` and again by
  `Core::oldest_first` re-sorting (`engine.rs:2970-2980`). S–M. **Done: confirmed as two halves of one rule with two keys (`ready`: across releases, by the copies' first start; `oldest_first`: within one, by each record's start time). `Saving::began_s` is the one key: `ready` holds a call behind an earlier one of its talkgroup by it, and `Core::save` tells each released call's events whole in that order (weighed best first still, as `Recent` needs); `oldest_first` deleted.**
- [x] **R** Panic recovery has one outer seam (`Engine::guarded`) but five
  inner reset sites with four outcomes and four `resets` counters
  (`engine.rs:1062-1080,1331-1342,2633-2651`, `conventional.rs:1197-1311`,
  `inband.rs:124-128`). Fix: `panics::Resets`. S–M. **Done: `panics::Resets` (count, `panicked` tells each and answers "make afresh", `left_off`) is the only counter, `RESETS` private; all five sites use it, with `panics::channel` for the one channel label. The outcomes stay what each part can do (made afresh, closed, site restarted), but they now agree: calls a panic ends end `decoderFailed`, the third panic is told the same way everywhere (the control channel's extra warning note dropped), and every part left off is in `Status::left_off` (voice channels too).**
- [x] **R** `CallEnd` is stretched: a moved call with no source for its new
  channel ends `Reassigned` (`calls.rs:1182`), panic resets end `Stopped`,
  the same as a user's Stop. S. **Done: `CallEnd::Moved` and `CallEnd::DecoderFailed` (SDK 0.23.0); `CallManager::end_all` and `Trunk::stop` take the reason.**
- [x] **V** `DropStage` is dead code that came back through a rebase
  (`trunk-app/src/protocol.rs:177-185`, no users; b7c7a6ca). Delete. **Done: deleted.**
- [x] **R** Corpus replay re-implements slot routing around `Unclaimed`
  (`trunk-pro/src/tape_file.rs:117-169`). M. **Done: `voice::Slots<T>` (the call on each slot and what slots with none decoded; `put`, `sort`, `advance`) is the one routing, used by the engine's `Channel` (`Radio::route`, `open_channel`) and `tape_file::run_voice`; `Unclaimed` is private to it.**
- [x] **R** A control channel's decode rate is computed four ways
  (`session.rs:90-102`, `stats/mod.rs:319-329`, `session.rs:1916,1969`). **Done: `problems::on_air_rate`, used by `stats` (minute, window, average), `session::decode_rate` (log check), and through its result the status summary and plugins.**

### 3.6 Radio edges

- [x] **V** 16-bit clipping rule twice (bug above). **Done: `I16Scale::clips` (section 2).**
- [x] **V** SoapyRemote's `remote=` is parsed twice: `soapy_remote()` strips
  the scheme and a trailing `/`, adds the port and lowercases
  (`trunk-app/src/config.rs:367-371`, #352); `network_address()` strips the
  scheme only (`:905-907`). One server spelled two ways gets two device keys.
  S. **Done: `Source::network_address` reads `remote=` through `soapy_remote`, which also drops a login; a test spells one server three ways.**
- [x] **R** `Takes` (#337) is computed for every source and used by the RTL
  driver alone (`runtime.rs:1019-1050`); two Airspy, HackRF or bladeRF
  sources on "first available" still open the same radio, and each driver
  words its own "(first)". M. **Done: `radio::open_taken` opens what `Takes` gives for RTL-SDR, Airspy, HydraSDR, HackRF and bladeRF (each lists its radios, then opens each it may take by serial, one refused passed over), each named by `Takes::said`; `radio_picks` says which radio a First-available source of those kinds takes, and Setup's hint says so. Partly true as reported: by the code, two Airspys on First didn't open one radio (the driver passes over one already claimed), but one on First could take the radio another source names. USRP and SoapySDR stay with their drivers' own search (named by device arguments, which `Takes` can't compare). Not tried on hardware.**
- [x] **R** Sample formats cost a `push_*` method in five consumers and a
  dispatch in four callers; `Session` and `Feeder` hold identical copies
  (`session.rs:755-797` vs `:1238-1279`). #388 added to each. Fix: one
  `IqSlice` and one `push`. M. **Done: `dsp::iq_slice::IqSlice` (`U8`, `I16`, `Real16`, `Iq`; `Block::iq`), one `push_iq` in the engine, `Feeder`, `Session` (through its `Feeder`), survey, profiler and meter, one `Channelizer::feed`; the 8-bit conversion (`samples::to_iq` too), peak and clipping rules once. Named `push_iq`, not `push`: the engine's float callers in `conventional.rs` tests (another step's file) compile unchanged. CPU (`perf/gate.py --against` the parent build, macOS hardware counter): p25-conventional +0.44%, dmr-conventional +0.30%, nxdn-trunked −0.11%; the radio stages are a few M instructions and swung ±10–30% between runs of the same build, so noise.**
- [x] **R** Open 11-29 items extended, not closed: found radios as per-kind
  JSON (three more shapes: `bladerf.rs:396`, `soapyremote.rs:124`,
  `airspy.rs:153`) and five `Caps` key formats. `RADIO_KEYS` is a hand list
  every new driver option must join (`iq_capture.rs:796`). **Partly done: `Caps` are remembered under one key, `(kind, id in lower case)` (`radio::remember`/`known`; the five key functions gone); `RADIO_KEYS` is gone for `Source::radio_settings`, which names every field of every kind as kept or cleared (the list had already dropped a bladeRF's bandwidth, an RFOne's input and a SpyServer's format and gain). Not done: found radios as one typed `FoundRadio`, and the `devices`/`radios` messages as one with `busy` for every kind: a wire change for Setup, onboarding, the browser build's Connect flow and `protocol.ts` together, which wants its own step (the 11-29 item it extends is still open).** **Done: found radios are one typed `trunk_app::protocol::FoundRadio` (`kind`, `by`, `id`, `label`, `caps`, `taken`, `openBy`) every driver's `found()` builds, shared with `protocol.ts`; the per-kind `json!` shapes (`radios_json`, `network_json`, `bladerf_json`, `airspy_json`, `soapy::json`, SoapyRemote's, RTL's `devices`) are gone. One `radios` message (control access) replaces the `devices` message and command and the per-driver `devices` arrays (`listRadios` / `findRadios`, `drivers` per driver). "Taken" is no longer a list-time USB claim: `open_taken` notes `Taken { at, why }` only when an open failed because something else had the radio (`Refused::Taken`), cleared on a later try, an open, or the radio gone; `openBy` (a `Held` from `Sink::holds`) says which source has it. The web reads it through `foundRadio`/`radiosOf`/`sourceCaps`/`radioInUse` and says taken with its age, never refusing it.**
- [x] **R** Two rules for "an address another device could use":
  `reach::usable` (`reach.rs:137-145`) and SoapyRemote's, which also skips
  docker and veth interfaces (`soapyremote.rs:51,130-134`). **Done: `reach::usable` (the address) and `reach::on_virtual` (the interface, the list moved from SoapyRemote) serve both; the routes no longer list a Docker bridge's address (a bug: a Pi running Docker offered `172.17.0.1`).**

### 3.7 "Which talkgroups" has a second shape

- [x] **R** `DelayRule { talkgroups, except_talkgroups }`
  (`trunk-app/src/config.rs:2531-2550`) has its own matcher
  (`plugins/delay.rs:98-140`) and its own picker
  (`web/src/Delays.tsx:100-146`), converting to the SDK shape and back. "Only
  these" with an empty list means every talkgroup there and is an error in
  `Talkgroups`. Fix: the rule holds a `Talkgroups` and renders
  `TalkgroupPicker`. M. **Done: confirmed; `DelayRule.talkgroups` is the SDK `Talkgroups` (no `except_talkgroups`), and `Config::problem` refuses one `filter()` refuses, as it does `recordTalkgroups`; `plugins::delay::Rule` holds its `TalkgroupFilter` (`passes` the matcher; `within` reads its lists through the SDK's new `allow()`/`deny()`); `Delays.tsx` renders `TalkgroupPicker` per rule with the system's talkgroup names (`TalkgroupsCell`, `modeOf` and the `pickMode` round trip gone). `inEffect` still mirrors the narrowing rule in the browser (older; not a talkgroup matcher). Config wire change, no migration (production's config has no delay rules).**

### 3.8 The web: untested copies, and judging again

- [x] **V** The browser judges in three new places: clean share at 70 and 90
  (`web/src/dash/CallQuality.tsx:13`, #341; the recorder has no such rule),
  a source's rate off (`data.ts:554`, the same predicate as
  `What::RateOff`), and `bySite` (**R**, `data.ts:130`, re-deriving
  `StorageSettings::keeps_sites`). **Done: confirmed all three; `cleanLevel` and the copy meter's 90/70 zones are gone (plain figures; the fate chip says which copy was kept), `deliveredRate` lost `off` and the RF card's **Rate** takes the level of the recorder's `rateOff` problem (`problemsOf`), and `bySite` is `keepsSites(config)` (wasm `configKeepsSites` → `StorageSettings::keeps_sites`). `THRESHOLDS.rateOffPct` is now unread but lives in `problems.rs` (another step's file). Older, not done: `Rf.tsx`'s "All carriers … ppm off" still compares with `THRESHOLDS.ppmOff` itself.**
- [ ] **R** `CopyFateKey`, `LossKind` and the problem kinds are hand unions
  that `the_fates_protocol_ts_names_are_the_recorders` does not check
  (`trunk-pro/src/protocol_tests.rs:761-776`). The browser decides "kept" by
  `c.fate !== "duplicate"` (**V**, `CallQuality.tsx:28`). S. **Done: problem kinds by an earlier step (`the_event_and_problem_kinds_in_protocol_ts_are_the_recorders`); the fates test now checks `CopyFateKey` (SDK `CopyFate::ALL`) and `LossKind`; "kept" is the SDK's `CopyFate::kept()`, carried in `fates().copy[].kept` (`CopyFateInfo`) and read by `copyKept()` in rules.ts.**
- [ ] **R** Kind-name string tests rose from 198 to 210. `byPlace` was added
  to `sourceKinds.gen.ts` and is read once, while `=== "rtlsdr"` is tested
  six times around it (`Setup.tsx:711,715,751,756`, `config.ts:208,218`);
  bladeRF and USRP wire formats and the oversample rate swap are in Setup and
  `config.ts` only. S. **Not done: every site named is Setup's radio pickers and sample-format fields, which the radio-drivers step owns at the same time; `config.ts:208,218` read `deviceIndex`, a field only the RTL-SDR variant has, so there the test narrows the TypeScript type rather than judging a kind (would need `byPlace` sources typed by it).**
- [ ] **R** Span tables three times (`protocol.rs:965-977`,
  `controller.ts:760`, `data.ts:168-175`); the recorder-name fallback twice
  (`advertise.rs:158`, `controller.ts:421`); two pagers and two row renderers
  for a unit's calls (`Radio.tsx:693-733`, `listen.ts:387-411`,
  `Listen.tsx:383-401`); four new formatters outside `fmt.ts`, one bypassing
  `formatMhz` (`data.ts:323`). **Partly done: the spans are one table, `trunk_app::protocol::SPANS` (key, label, seconds), read by `StatsQuery::span`, written to `web/src/spans.gen.ts` (`the_webs_spans_are_these`), whose labels and days `rangesFor` reads; `StatsRange` is one type in protocol.ts (controller's copy gone, `statsQuery.range` uses it), checked against `SPANS` in the fates test. Formatters: `data.ts:323` used `formatMhz` already (earlier step); `CallQuality`'s `secs`/`db` and Listen's call length are `num`; `SitesTable`'s `{x.share}%` left (the recorder's rounded figure, `pct` would change "85.2%"/"0%"). Not done: the recorder-name fallback (Reach previews a draft config's name, so the browser needs the rule itself; a wasm call per render for `trim() || computer` didn't seem worth it, and the recorder adds "Trunk Recorder Pro"/"(2)"/63-byte cut the page never shows: maintainer's call); the two pagers and two row renderers for a unit's calls (an M redesign: which row look wins, and Listen's radio search pages several radios into one store).** **Done: the two pagers are one, `web/src/callPages.ts` (`nextPages`: what to ask per list, the cursors kept, the next page, the store's `error`, a list with no more stops; `withPages` takes a page in): the Radio page's Calls card (`callsPage`, one list, the recent calls taken when the store can't look it up) and Listen's `loadRadios` (several radios merged into `found`, the recent calls left out) both page through it; `merge` moved there with them. Each keeps its own row, as decided (no visible change). Listen's whole-history `loadOlder` (cursor from the greeting's `history`) still asks `callsQuery` itself. Tests: dash.test Calls card (older, error, no more) and listen.test as before.**
- [x] **R** Plugin docs are stale for #341: `docs/developer/plugins/events.md`
  still shows and describes `sites` (removed in SDK 0.22.0), does not
  describe `copies`, and lacks `notPicked`. **Done: `events.md` shows and describes `copies` (`CopyFate`, `source_id`), no `sites`, and `notPicked` among `reason`s; `writing-plugins.md`'s `testing::call` note says `call.copies`.**

## 4. Held up (checked by the reviewers)

`sdr::pump`, `Silence`, `radio::open`, `Source::gain()` in every driver;
`Block::I16 { scale }` and `WireFormat` shared; `Delivery::of(Source)` keyed
on the source, not the kind; one mDNS daemon for advertise and SoapyRemote
discovery; `CallManager::heard`, `admit`/`gate`, `Session::lost`,
`Core::save`; `fate.rs` as the one table, labels through wasm;
`CallRecord.sites` replaced by `copies`, not kept beside it; `accept` and
`commit_config` for the Record switch, plugin settings, tuner and Bonjour;
`migrate.rs` unchanged; `Problem`, `About`, `What` defined in the SDK and
re-exported; `SourceScope` one builder; `About::of` the only gate builder for
messages; `access::identify` the one identity decision (the 401);
`access::view` macros forced a decision on every new config field; one
`StoredCall` builder; the Overview feed and Events page one renderer;
`CallQuality` one component; `systemNamed` and `SignalChips` in Tones;
`addFoundSite` one function; no `window.confirm`.

## 5. Suggested order

1. Access and bugs: `radios` and event paths to View; `CallCopy.source_id`;
   `Problem.level`; the clipping rule; the pitch bounds; plugins' decode
   rate; delete `DropStage`. All S.
2. Events as edges of the problems list (3.1), with the TETRA codec and the
   panic "left off" state as problems. L, and it removes the name keys of
   3.2 on the way.
3. Ids on the remaining new wire fields (3.2) and `may_know` into the gate.
4. TETRA's edges (3.3): `repeats_grants`, one `site_fields`, neighbour
   identity from the recorder.
5. Tone tolerances (3.4), then multi-site `could_hold` and `panics::Resets`
   (3.5).
6. `Talkgroups` in delay rules (3.7); `IqSlice` and `Takes` for every driver
   (3.6); the TS union test and the kind-table flags (3.8).
