# Architecture review, 2026-11-29

Reviewed at main `fcbe55c4`, 331 commits after the last review
(`architecture-review-2026-11-20.md`, merged as `1c40343`). The question this
time was narrower: where did the last week's code duplicate something or
bolt a feature on beside a general mechanism, and what would the one shared
type, rule or path be. Nine read-only reviewers: radio drivers, gain / survey
/ squelch, the engine's call lifecycle, protocols, session / config / files,
server / access, plugins / SDK, the web, and one tracing five concepts end to
end. Nothing was built, run or changed.

How to read the marks:

- **V**: I read the cited code myself and the claim holds (by reading; no
  failing run backs any of these).
- **R**: a reviewer reported it; not re-checked. Confirm before fixing.
- Open items of the November 20 tracker are not repeated unless they changed.

## Verdict

What the last review built held up. `Watched<S>` took LTR with no special
case. `may_take` is the one plugin predicate. `apply_config` is still the one
apply step. `GainPlan` absorbed SoapySDR elements, network radios and HackRF.
`sdr::Radio`/`run_with`, `Silence`, `radio::open`, `files`/`Folder`,
`HzRange`/`ScanRange`, tones, `radio_picks`, `Caller`, `Command::needs`, and
the wasm rules bridge are each one mechanism that the new code used.

The duplication is where no such mechanism existed yet, so each PR brought
its own. Seven themes, in order of what they cost today:

1. **A call's fate has five enums and six spellings.** `Reason`, `NotSaved`,
   `CallEnd`, `DropStage`, `Attempt`/`Outcome`, each with its own strings, and
   two exits for a lost call that do different things. The dashboard shows
   none of the new ones.
2. **Identity by label came back.** System ids went through the run; sources
   never got one, and the features since (log topic, dropped calls, monitor
   events, tuner keep, undo) key by source label, short name or
   `system/site` text. One of those lookups reopens the plugin `log` leak.
3. **Two descriptors are missing.** Radio kind has no `KindInfo` (about 12
   string tables in Rust, about 110 `src.type ===` tests in the web), and the
   system-kind descriptor from the last review covers too little, so LTR
   falls through string defaults in survey, site check and sharing.
4. **Health is judged twice.** The recorder raises events from its
   thresholds; the browser re-derives the lights from raw series with its
   own. Several problems reach the user only as log lines.
5. **Config has three ways in, each with a different set of rules.**
6. **The plugin gate's inputs are hand-built.** The predicate is one; the
   `About` it reads is built at ten sites from three keys, and the archive
   counts results instead of knowing who owes one.
7. **Trunked and conventional still consume decoder output twice**, and each
   feature of the week was added to both, or to one.

## 1. Bugs found on the way

### Privacy and access

- [x] **V** Plugin `log` topic skips scope and delays for a site with its own
  name. A record's system is `"<system>/<site>"` (`trunk-app/src/session.rs:1109`,
  used at `:1193`); `Shared::log_line` resolves it with an exact short-name
  match (`trunk-pro/src/plugins/host.rs:894,1002`), gets "no system", and
  then `may_take` passes it and `Delays::delay` answers zero
  (`plugins/delay.rs:148`). Call start and end lines of a system the plugin
  is off for, or delayed for, arrive at once. Fix: records carry `SystemId`
  and site id; an unknown system fails closed. TonePattern uses the same
  lookup (`host.rs:432`). **Done: log records carry LogSystem (SystemId, SiteId, label) from the session; host fails closed on an unknown system; TonePattern goes by its system_id.**
- [x] **V** The View allow-list has two gaps. `listen_config` withholds bind,
  origins and machine paths (`trunk-pro/src/access/view.rs:36-38`), but the
  `host` message carries `reach` (bind and every LAN, tailnet and tunnel
  URL, `monitor.rs:141-142`) to audience Everyone
  (`trunk-app/src/protocol.rs:588-594`), and `/api/v1/storage` returns the
  database path to listen callers (`api_v1.rs:155`). Low severity. Fix: a
  Control-only part of `host`; drop `path` for Listen. **Done: reach is its own Control-audience ToClient::Reach message (greeting too, schema regenerated); storage path withheld from Listen callers. Follow-up (step 2): the `host` message's `platform` still named the disks', folders' and Spotlight's paths to View; it is now `Out::Split` (as the config is) and `access::view::listen_host` leaves out `path`, `mount`, a folder's `detail` and `fix`, and `spotlight`.**
- [x] **V** The plain-HTTP refusal keeps its own list of what a credential
  is: `tls.rs:319-333` covers `/api/login` and `/api/passkey/`, not
  `POST /api/app/token` (code + PKCE verifier) or `/api/app/approve`, which
  get a redirect instead. Fix: `access::carries_credential` beside
  `identify`, sharing the sign-in path list. **Done: access::carries_credential (path list SIGN_IN + Authorization/token/cookie/Cloudflare header), tls.rs uses it; tests in tls.rs. A configured proxy header isn't covered (tls has no config).**
- [x] **R** `call_file` confines by `Component::Normal` only and follows
  symlinks; `folder_file` canonicalises (`server.rs:1016-1048` vs
  `:1088-1130`; a third check in `interfaces/mod.rs:144-148`). One
  `confined(root, rel)`. **Done: paths::confined(root, rel) canonicalises; call_file, folder_file and Manifest::screenshot use it; test in paths.rs.**
- [x] **R** `sitesOff` never applies to call start / update / end, audio,
  voice or taps: their `About` is built without `sites` though `CallInfo`
  has `site_id` (`host.rs:425-432`). Confirm intended behaviour first.
  **Decided 2026-11-29: plugin scope for calls stays per system; `sitesOff` does not apply to calls.**

### Calls lost or miscounted

- [x] **V** A call lost on the host side is half-reported. The engine's
  `Event::NotSaved` emits the capture fact, a `Body::Dropped` record, the
  `DroppedCall` and both tallies (`session.rs:1553-1568`). The host's
  WriteFailed and NoData paths (`trunk-pro/src/runtime.rs:1354-1358,
  1407-1411`) reach only `Session::not_saved` (system tally, `:1611`) and
  `call_dropped`. A capture rule on `writeFailed`/`noData` can never fire,
  the per-site series never counts them, and the "saved" signals (the
  `call.end` fact, audio bytes, `heard.note`) have already fired.
- [x] **V** A failed M4A whose WAV fallback also fails is listed as saved:
  indexed and published at `runtime.rs:1422-1423`, the fallback result only
  sets `wav_written` (`:1438-1441`).
- [x] **V** A held product is booked as a held call. `PluginHost::product`
  passes `Some(rel)` (`host.rs:584-594`); the hold takes an archive ticket
  (`plugins/hold.rs:232-236`); on drop `result_at` decrements `left` for any
  label (`plugins/archive.rs:293`). A delayed plugin that only takes products
  can settle a call's files before a real taker reports. **Done: hold Item has a Kind (Call/Product); only a call takes an archive ticket, is released and reports Skipped.**
- [x] **V** The log says "no audio, or shorter than the minimum" for every
  not-saved call, Encrypted and Noise included: `Body::Dropped` carries no
  why (`trunk-app/src/log.rs:285`). **Done: Body::Dropped(NotSaved); text from NotSaved::says() (calls.rs); test in log.rs.**
- [x] **V** The noise verdict is conventional only. `steady` is set at
  `trunk-core/src/trunk/conventional.rs:1775` and nowhere else, so
  `drop_noise` (`record.rs:619`) never applies to a trunked analog call
  (SmartNet FM, LTR). Needs tuning data before turning on.
  **Decided 2026-11-29: the noise verdict stays conventional-only (squelch-started calls).**
- [x] **R** EDACS ProVoice has no `TrackerOut::Ended`, so its calls split by
  timeout only and `end_reason` is never `terminator`
  (`edacs/mod.rs:95-125`). Reuse the `Ending` gap detector
  (`trunk/voice.rs:1005-1030`).
  **Confirmed, done (step 7, 1e392468): the ProVoice channel has an `Ending` (frames stopped for the transmission gap, 0.5 s) and says `Ended`; test `provoice_frames_stopping_end_the_transmission`. Not proven on air (no EDACS here).**
- [x] **R** A duplicate and a skipped conventional call never become a
  `CallDropped` (`session.rs:1425-1614`).
  **Decided 2026-11-29: duplicates (`Event::Duplicate`) and skipped conventional calls are normal, not dropped calls.**

### Sources

- [x] **V** Two sources with the same label share one stats series and one
  event `source` (`stats/mod.rs:300`); the gain tuner saves to the first
  source of that label though it was handed the index
  (`trunk-pro/src/tune.rs:290`); a capture rule turns an unmatched label into
  source 0 (`iq_rules.rs:272`). **Done: tuner saves by config index (label must still match); iq_rules monitor_fact returns None for an unmatched label; stats/mod.rs left alone as asked.**
- [x] **V** A SoapySDR source with element gains and no overall gain reads
  back as no gain (`radio/soapy.rs:434`), so nothing reports asked vs set at
  open. **R**: SpyServer never calls `sink.gained` though it clamps
  (`spyserver.rs:404`). **Done: SoapyConfig::gain returns Gain::Soapy; gain_set(asked); SpyServer calls sink.gained after start; Caps.rates is Option so elements are remembered when rates failed. Test for gain().**
- [x] **R** SoapySDR remembers gain elements only when the rate listing
  succeeded (`soapy.rs:642-644`), leaving the tuner without elements.
  **Was true; already fixed by the earlier readback commit (bee76e16: `Caps.rates` an `Option`, remembered when either the rates or the elements were listed). Step 4 pinned it: `caps_of` and a test that elements alone are remembered and reach `reported_gains`.**

### Protocols and config

- [x] **V** A survey for an LTR system loses its type: the list at
  `trunk-app/src/survey.rs:101` has no `"ltr"`, so it runs all five other
  receivers. **Done: survey type parsed through SystemKind::ALL; test over every kind.**
- [x] **V** `Site::protocol` ends in `else Protocol::P25`
  (`trunk-app/src/config.rs:1337-1349`); a SmartNet config error becomes P25
  too. **Done: exhaustive match on SystemKind; SmartNet with a bad plan stays SmartNet (standard 800 plan), problem() still reports it; test.**
- [x] **V** A failed save leaves different states: `SetConfig` swaps and
  applies anyway (`server.rs:1747-1753`), `edit_config` reverts
  (`:1594-1597`). **Decided 2026-11-29: a failed config save keeps running the new config** (step 3 makes `edit_config` do as `SetConfig` does).
  **Done: `commit_config` keeps the new config on every path; `Committed.unsaved` is told as `configSaved.error` to a `setConfig`'s sender and, for `edit_config`, as `ToClient::save_error` to every browser, which also closes part 1's gap (a failed plugin or interface add or remove sets Setup's "failed"). Test with an unwritable config path.**
- [x] **R** `UndoRestart` and 12 other `edit_config` callers skip
  `auth.problem()`, `iq_rules`, the id floor and label following.
  `name_problem` never runs on `setConfig`.
  **Confirmed true and done: all of it is `accept`, run by every path; `name_problem` is now a refusal of a change that brings the problem (it only ever ran at Start). One rule for every check: a problem the config already had (hand-edited) doesn't stop an edit that leaves it alone; at startup all are warned.**
- [ ] **V** `keep_ids_from` floors system ids only; site ids have none
  (`config.rs:3022-3038`).
  **Left: true, but a site id is kept nowhere the store indexes (only in a call's detail JSON), so a floor would need a scan of every call's detail; `next_site_id` already never gives an id twice within a config's own lineage. Only a config file restored from before a site was removed can reuse one, and then old calls read as the new site's in their `site_id`. Decide whether a stored site-id floor is wanted.**
- [x] **R** A DMR LC position out of range is accepted where P25 refuses it
  (`dmr/gps.rs:16-31` vs `p25/gps.rs:26`).

### Web
 **Done: same Position::new; note: DMR's signed fields can't exceed the globe, so no behaviour change, the check is now shared.**
- [x] **V** `callDropped`, `history.dropped`, `unitEvent`, `notSaved/why/*`
  and `end_reason` are typed in `web/src/protocol.ts` and used nowhere:
  "lost calls say why" has no dashboard side. Confirm it isn't meant for
  Trunk Monitor alone. **Decided 2026-11-29: lost calls show in the dashboard too.**
  **Done for calls: `callDropped` / `history.dropped` are the controller's `dropped`, listed as Lost calls
  on a system's Radio page; `notSaved/why/*` is Not kept in its Call outcomes; `end_reason` a hover on a
  call's length (Listen, a talkgroup's Calls). `unitEvent` is for step 6 (the Unit topic).**
- [x] **V** A failed save is detected by a regex on the message text
  (`web/src/controller.ts:559`). **Done: ToClient::Error.save (save_error) set by the store's failure report and edit_config's direct callers; regex removed.**
- [x] **R** `licenseWaiting`/`callSignWaiting` time out without deleting
  their entries (`controller.ts:1827,1840`).

## 2. Structure

### A call's fate: one type, one exit
 **Done: giveUpOn() deletes the entry on timeout (no test: needs fake timers).**
- [x] **V** Five enums: `Reason` with two spellings (`as_str` snake, `key`
  camel; `trunk/calls.rs:155-193`), `NotSaved` (`:198-231`), `CallEnd`
  (`:310-339`), `DropStage` + `why: &'static str`
  (`trunk-app/src/protocol.rs:40-118`), `Attempt` (6) collapsing to
  `Outcome` (3) + free text (`trunk-recorder-plugin/src/queue.rs:466-484`).
  `session.rs:1534-1538` matches the strings `"no_source"`/`"no_recorder"`.
  The SDK got `CallRecord.end_reason: String`.
  **One type**: an SDK `CallOutcome { stage, why, detail }` with one serde
  spelling, re-exported by core; `DroppedCall`, `Body::Dropped`,
  `CallInfo.reason`, `end_reason` and the series keys derive from it.
  `Outcome` gains `Declined` and a reason code.
  **Done: SDK `fate.rs`: `NotRecorded` (was `Reason`), `NotSaved`, `CallEnd`, each with one camelCase serde name, key and label; `CallLoss` (`stage` + `why`, typed per stage) flattened into `DroppedCall`; `CallInfo.reason` and `CallRecord.end_reason` are typed; `Outcome::Declined` (no separate reason code: a plugin's reason stays its own words).**
- [x] **V** **One exit**: `Session::lost(record, why, detail)` for the engine
  event and the host's `EngineCmd::NotSaved`; the "saved" side effects move
  after the write. Closes the two lost-call bugs and the M4A one.
  **Done: `Session::lost` (the engine's `Event::NotSaved`) and `Session::lost_by_platform` (`EngineCmd::Lost`, from `lose` in `finish_one`); `Session::saved` (heard codes, audio bytes), `call.end`, the concluded message and history wait for the audio on disk.**
- [x] **R** notSaved is counted twice (`stats/mod.rs:368-371`,
  `trunk/tally.rs:80`), disagreeing by reason. Count once by (system, site,
  why); the system figure is the sum.
  **Done: the engine's `CopyTally` is the one count (the platform's lost calls too: `Engine::count_not_saved`); a system's `notSaved` series are `tally::report_not_saved` over its sites' and channels'; stats' own count is gone.**
- [x] **R** `DroppedCall` and `CallFacts` each have two hand-built
  constructors (from `Call`, from `CallRecord`), plus `CALL_KEYS` in
  `iq_capture.rs:847`. One `From<&CallRecord>`.
  **Done: `DroppedCall::of(&CallRecord, CallLoss, detail)` and `From<&CallRecord> for CallFacts`; `Unsaved` carries its record; a never-recorded call gets a stub record; `CALL_KEYS` is `CallFacts::keys()`.**
- [x] One generated label table in the web for both stages (replaces
  `REASONS` in `dash/Radio.tsx:29` and `reasonText` in `dash/Calls.tsx:78`).
  **Done: `callFates()` / `fateLabel()` (rules.ts, from the SDK's `fates()` through wasm).**

### Identity

- [x] **V** Sources: eight keys (index, `label()`, `key_part(label)`, title,
  name, `radio_id`, opened serial, SDK `SourceScope`) and three rules for
  "which source has this label" (first match, nth of that label in
  `Config::same_radio` and again in TS `runningSource`, all matches).
  `.label()` call sites went 26 → 36. `follow_source_labels`
  (`config.rs:3602`) patches one consumer.
  **One id**: `SourceId` assigned as `SiteId` is; stats, AutoTune, tuner
  keep, `receiveOn`, events, Release/Resume and `DroppedCall` key by it;
  label and title are display only. Deletes `follow_source_labels`,
  `same_radio`, `runningSource`, `configIndex`.
  **Done (step 4): `SourceId` (trunk-core, as `SiteId`), `Source.id` and `Config.next_source_id`, assigned with the systems' and sites' (`assign_source_ids`, never reused; a browser that adds a source numbers it with `configFreeSourceId`); `receiveOn` is `Vec<SourceId>` (an older config's labels are read as ids, `migrate::source_ids`); series `src/<id>/…` (`metrics::source_key`), source events (`source`: id, `title` kept), `status.sources[].id`, the saved tune (by id), the tuner (`keep` finds it by id), `tuneGain`/`TuneReport`/`releaseRadio`/`resumeRadio` and a `DroppedCall`'s `source` all by id. `follow_source_labels`, `same_radio`, `runningSource` and `configIndex` are gone (`Config::source_at`, `sourceIndex`). A capture's decode config keeps the ids, so its `receiveOn` needs no relabelling. The SDK's `SourceScope` keeps its fields (its `key` is `src/<id>`); a `source_id` on it is a suggested SDK addition, not made.**
  **Follow-up (user's ask, 2026-11-30): series go by the radio, not the row.** `metrics::source_keys` (replacing `source_key`) gives `src/<kind>-<serial opened>` or `src/<kind>-<address>` (network radios, without a login: `Source::device`), and `src/<id>` for no serial or a serial two running sources share; known at Start for network/file/stream, at `SourceMsg::Opened` for USB (`Session::key_sources`), changed only as a radio opens (resumed onto another, or another source opening with the same serial; the meter totals reset). `status.sources[].key`/`device`, `device` on the `source*` events; `receiveOn`, tuner, release/resume, `callDropped.source` and problems stay on `SourceId`. No migration of `src/<id>/…` history.
- [ ] **V** Systems and sites, new by-name keys since `SystemId`: log topic
  `log:<shortName>`, log records' `system/site` text, `DroppedCall.system` /
  `.site`, MonitorEvent `system`/`site`, per-site series
  `sys/<name>/site/<siteName>`, `preferredSite` by name (renames followed
  only in the browser, `web/src/Setup.tsx:2683`). The plugin host uses three
  lookups (`id_at`, `id_named`, `system_id`-else-name).
  **One ref**: SDK `SystemRef { id, short_name }` / `SiteRef` on every host
  message and log record, so `About` needs no name lookup.
  **Done for plugins (step 6): every host message already carried `system_id` and `short_name` (and calls, units, tone patterns `site_id`); the ones that didn't now do (`LogLine` `system_id`, `site_id`, `talkgroup`; `TonePatternEvent` `site_id`; `ChannelScope` `system_id`; `AudioChunk` `decrypted`), so no `SystemRef` type was added (flat fields, as `CallInfo` has them) and the host's `id_at`, `id_named` and the system-id-else-name lookups are gone; `systems_of` finds a system by id. Not done: the browser-side by-name keys (`log:<shortName>`, `DroppedCall.system`, MonitorEvent, `sys/<name>/site/<site>` series, `preferredSite`).**

### Kind descriptors

- [x] **R** Radio kind: `kind_name`, `radio_id` (string → family number),
  `label`, `rates::of_kind(&str)`, `steady_max`, `gain.rs:422-550`,
  `runtime.rs:884-910`, survey, `radio/mod.rs:325-380`, plus
  `SOURCE_KINDS`/`DRIVER_KINDS` in `web/src/config.ts` and `src.type ===`
  tests in Setup (74), Survey (13), Onboarding (10), the wasm worker (6).
  Ports and the 2.4 MSPS limit are retyped in Setup (`:1218`, `:1432`).
  **One table**: `SourceKind::info()` as `SystemKind::info()` is (name,
  family, id field, rates, steady max, port, tunable, releasable, gain
  knobs), generated to TS; `radio_id` and `rates` take the enum.
  **Done for what is a fact of the kind (step 4): `SourceKind::info()` → `SourceInfo` (key, label, device field, hex ids, rates, free rate, steady rate, radio or not, port, network, native/library, SoapySDR name, live AGC, bias-T, whole ppm, audio), written into `web/src/sourceKinds.gen.ts`; `kind_name`, `rates::of_kind`, `steady_max`, `radio_id(&str)`, `SOURCE_TYPES` (which lacked `stream`), soapy's `NATIVE`, and the web's hand copy of labels, rates, ports, 2.4 MSPS and bias-T/AGC flags are gone (the web keeps its copy: a new source, hints, install commands). Left, as code and not a table: the per-kind arms of `GainPlan::of` (gain knobs: axes depend on the config, not only the kind), of `spawn_source` and of the survey's RTL-only gain sweep (see Radio drivers), and Setup's per-kind fields (`src.type === "usrp"` shows the antenna).**
- [ ] **V/R** System kind: kind still a string in survey
  (`trunk-app/src/survey.rs:69-101`, `trunk-core/src/survey.rs:575`), site
  check (`sitecheck.rs:144-179`), sharing (`share.rs:312`), SDK health
  (`health.rs:332`), taps (`trunk-app/src/taps.rs:104`). Identity fields
  answered four ways that disagree (`control.rs` per protocol,
  `KindInfo.site_lock`, sitecheck, `dash/Decode.tsx:460-488`): the engine
  says DMR Tier III and LTR-Net state a site, Setup offers no lock. Labels
  exist five times (`SYSTEM_TYPES`, `KIND_LABEL`, Onboarding's list).
  **Extend the descriptor**: identity fields (with label and hex),
  `shareable`, survey receivers, listen time, Setup field flags; exhaustive
  matches; the web's unions are `keyof typeof SYSTEM_KINDS`.
  **Step 6 did only the SDK's part: `SystemInfo.kind` and `SiteScope.protocol` are the SDK's `SystemKind` (with `conventional`; the config's trunked `SystemKind` stays, joined by `From`), a log line's `level` the one SDK `Level` (the recorder's own log levels too), a tap chunk's `voice_mode` an SDK `VoiceMode`. The survey, site check, sharing and Decode strings are still words.**
  **Done (step 7, 42975812): the identity fields are one list, `trunk_core::trunk::identity::site_fields(SystemKind)` (DMR: colour code, network, site; NXDN: SysID, site, RAN; LTR: site), which P25's, SmartNet's, EDACS's, NXDN Type-C's and DMR's control channels return (variants that state fewer say so: Capacity Plus, Type-D, and now LTR Standard, which states none, so a site lock can't hold one off for ever); `IdField::hex`, `IdField::own_field` (colour code, RAN: a site's own field). `KindInfo` carries `site_fields` and `site_lock()` (but own fields), `choice` (Setup's name), `shareable`, `listen_s`, all in `systemKinds.gen.ts`; `site_lock_fields` (unused) is gone. **Setup offers a site lock for DMR (network, site) and LTR (site)**, as decided. Typed now: the site check (`judge_all`/`quality` take `Option<SystemKind>`; LTR decodes as nothing, where it took any control channel), the survey's receivers (`Receivers::of(SystemKind)`), `LookFor.system_type`, sharing (`shareable`). The web's `SYSTEM_TYPES`, `KIND_LABEL`'s copy, `SHAREABLE`, `defaultListenS`'s numbers, Setup's `LOCK_INPUTS` and the Decode identity line's per-kind fields come from the table. Left: SDK `health.rs:332` (SDK frozen); Setup's per-kind fields (modulation for P25/SmartNet, bandplan, NXDN type) stay code; `survey::Kind::as_str` names decodes, not system kinds; `taps.rs:104` was already a `VoiceMode` (false).**
- [x] **R** Watched-site detail is a struct, a `json!` arm, a TS interface
  and a component per protocol (`session.rs:1854-1900`,
  `dash/Systems.tsx:169,253,338`); EDACS shows nothing. One serde
  `WatchedDetail` from `WatchedSite::detail()`, one component.
  **Confirmed, done (step 7, d56b6c22, 4bb17d7b): `session::WatchedDetail::of(&ProtocolStatus, name)` (kind, facts, numbered carriers with role / own code / calls, channel table, unknown numbers, DMR's `sysCode`), serde, in `decodeDetail.sites[].watched` and a capture's `trp:state`; one panel, `WatchedSites`; `protocol_detail`, the three TS interfaces, `DmrSites`/`NxdnSites`/`LtrSites`, `dmrText`/`nxdnText` are gone. Made from the status in trunk-app, not a `WatchedSite::detail()` in core (the status is core's, its page shape the app's). Left: EDACS still shows none: `ProtocolStatus::Edacs` carries no status (its site has no carriers table to report); adding one is protocol work.**
- [ ] **R** Hand mirrors of Rust constants in `web/src/config.ts`
  (bandwidths, squelch limits, `watchedChannels` with LCN ranges, the
  short-name regex three times, defaults). Export through `rules.rs`.
  **Left (step 7 was the engine and protocols): partly stale, `nameProblem` and the defaults already come through `rules.ts`; the bandwidth, squelch and `watchedChannels` copies remain.**

### Health and attention

- [x] **V/R** Thresholds decided twice: clip (`stats/mod.rs:47` vs
  `dash/data.ts:326`, `Rf.tsx:90`), disk (5% vs 5/10%), spool; CPU, memory,
  temperature and "peaks at full scale" exist only in TS, so no event,
  plugin or Trunk Monitor hears of them. The tuner's "this gain is fine"
  exists only in TS (`gainTuned`), so the quiet alert fires where the
  dashboard is green.
  **Confirmed, done (step 5, b8551555, 43f7d1aa): every threshold is in `trunk_app::problems` (its judges take plain facts and are tested there); the page's copies (`siteHealth`'s lines, `gainOff`/`gainTuned`, `sourceHealth`, `systemRadioHealth`'s 300 s, `platformHealth`'s disk/spool/memory/CPU/heat lines, `pluginHealth`'s 5%, the figures' colours and the meters' zones) are gone: the page colours by the list and draws zones from `problems.gen.ts` (`THRESHOLDS`). The tuner's verdict is `TuneReport::vouches`, told to the session (`EngineCmd::GainTuned`), so `sourceQuiet` no longer fires for a gain it vouches for. `stats::CLIP_PCT`, the monitor's `DISK_LOW_PCT`/`SPOOL_*_PCT` and its own edge state are gone. Changed by moving: drops and clipping judged over 10 s for events as for lights; a control channel's usual rate is this run's last day (the page's was the stored history's: a fresh start has none for 90 minutes; seeding it from the stats store is left); a plugin's failed share is its last hour's, a deleted spool a warning for a day (both were "since this browser's Reset counts"); `diskLow` comes at 10% too.**
- [x] **R** Log-only problems: store off, writer stopped, failed batch,
  backup or retention failed, no M4A encoder, not shared with the directory,
  capture rules not started.
  **Checked: writer stopped, a failed batch, backup and retention were log-only, and are now `writerStopped`, `writeFailed`, `backupFailed`, `retentionFailed` about the store (cleared at the next success: `db::writer::Faults`, `Db::facts`) (cdc51d47). Partly false: store off was also an `error` message in every greeting (now `storeOff` on the list, and the greeting's message is gone); no M4A encoder showed in Setup's M4A chip (red only when a plugin wants M4A; `archiveM4a` without one was log-only): now `noEncoder` about the computer, judged by one rule (`plugins::takes_m4a`, which the plugin host shares). False: not shared with the directory isn't log-only: `status.systems[].share` has `state: "error"` and the error, which Setup's share card shows; left as it is. Left: capture rules not started only when the OS can't start a thread, a log line still (not worth a kind); a single change failing inside a batch is still a log line (urgent ones are already told the user).**
- [x] **One list**: the recorder holds `Problem { about, severity, what, fix,
  since }` per source, site, plugin, folder, store and host, as it already
  does for the clock and folders. Events are its edges; the browser's
  `Health` is the worst of the list; api_v1 serves it.
  **Done (b8551555, 43f7d1aa, cdc51d47, 4b4ed599): `trunk_app::problems::Problem { about, level, what, since }`: `about` an `About` by id (source `SourceId`, site `SiteId`, system `SystemId`, plugin id, folder/disk name, computer, clock, store), `level` the SDK's `Level` (`info` a suggestion, `warning`, `error`; `State` didn't fit: it has no suggestion), `what` a typed `What` with its figures (no `fix`: the page words the fix, the folder's stays in `platform.folders`). The session's list is in each `stats` (`problems`), the computer's, store's and plugins' in each `host` (listen access without the plugins'), `List::set` keeps `since` and gives the edges; the browser's lights are the worst of it; `GET /api/v1/problems` serves both (`runtime::Judged`). Events: the existing kinds stay (Trunk Monitor reads them) and are the list's edges (`source*`, `controlLost`/`Regained`, `diskLow`, `spoolLow`/`Recovered`); the computer's and store's problems with no event of their own are `problem`/`problemGone`. Left: the session's new kinds (`ppmOff`, `rateOff`, `fullScale`, `controlPoor`, `underUsual`, `noRecorder`, `outOfBand`) have no event (lights and the list only); the clock's problem is still its own sentence (`clockOff { why }`), not its figures; the page's "No site set up" (a config fact, not a measurement) stays the page's.**
- [x] **R** Control-channel decode share computed three ways with 4800 baud
  typed in (`trunk-app/src/tune.rs:50,187`, `dash/Decode.tsx:104`,
  `dash/Overview.tsx:103`) beside SDK `CcReport`. `CcReport::decoded_share()`.
  **Partly true, done (f6751c25): P25 coverage was computed twice with 4800 typed in (the tuner, Decode's `/48`); it's now one series, `<site>/cc/coverage`, written by `Stats::coverage` over the symbol rate the engine says (`SiteStatus::symbol_rate`), which the Decode page shows and the tuner scores by (`P25_SYM_S` gone). Not a third way: `Overview.tsx:103` is the share of messages decoded (`good`/`good+bad`), another figure. No `CcReport::decoded_share()`: the SDK's types are frozen, and `CcReport` already carries `airSym` and `symbolRate` for plugins.**

### Config: one way in

- [x] **V** Three paths: `SetConfig` (`server.rs:1722-1756`), `edit_config`
  (`:1586-1602`), startup (`main.rs:1024-1052`), each with its own subset of
  `iq_rules`, `auth.problem`, `tls::problem`, `keep_ids_from`,
  `load_channel_files`, `follow_source_labels`, `name_problem`, version
  check and save-failure policy. **One**: `Config::accept(new, cur, env)`
  (checks then normalisers, refuse-or-warn per rule) under one
  `commit_config`. Decision needed: what a failed save does.
  **Done as `server::accept(new, cur, config_path, floor)` (normalisers: id floor, channel files, interface ports, source labels; then the problems: capture rules, signing in, HTTPS files, system names) under `commit_config(ctx, expect_version, edit)`, which `SetConfig` and `edit_config` both are. It lives in trunk-pro, not on `Config`, because two of the checks (`tls`, `iq_rules`) do. Startup calls `accept` (warning what it finds) but keeps its own save (`migrate::save` keeps the old file beside it) and `Config::load` (the CLIs read through it too, so it still reads channel files and gives ports: done twice at startup, cheaply). The version check is `commit_config`'s `expect`, which only a browser's edit has.**
- [x] **V** "Applies without a restart" is two hand lists: `at_start()` and
  `undo_restart()` (`config.rs:3440-3501`). One `live_parts(from)`.
  **Done: `Config::live_parts(run)` (the old `undo_restart`); `needs_restart` is `self != self.live_parts(run)`, `at_start` is gone. The wasm export keeps its name (`configUndoRestart`).**
- [ ] **R** Host and origin parsing in seven places with different edge
  handling (`server.rs:891-944`, `reach.rs:120-247`, `access/app.rs:121-169`,
  `config.rs:2418-2450`, `tls.rs:302`); scheme answered three ways (request
  for OAuth issuer, config for passkeys). One `Origin` type.
- [ ] **R** "A person with Control on the built-in page" restated in six
  routes (`server.rs:443,546,695,738,801`). Extractors per level.

### Plugins and the SDK

- [x] **V/R** `About` is hand-built at about ten sites; the "off" test is
  re-implemented for Status and Totals. `About::of(&HostMessage)`.
  **Done: `About::of(&HostMessage)` (and `About::record` for a stored call), `Scope::off(system, site)` for may_take, hello, status and totals; calls (concluded included) have no site in an `About`, as decided; a message of a system the run doesn't have goes to no plugin (`Shared::known`).**
- [x] **V** The archive counts (`Pending.left`) instead of holding the set of
  labels that owe a result; takers are counted at plan time and again at
  dispatch, with `renew` able to change scope between. `owed: BTreeSet`.
  **Done: `PluginAudio.takers` is the set of labels, decided once; `concluded` gives the call to those alone and returns the ones it couldn't (reported skipped at once); `result` ignores a label that doesn't owe one. A plugin killed while owing still fails after the hour.**
- [x] **R** Hold `Item.call: Option<String>` means "is the concluded line";
  give it a kind so only a call touches the archive. **Done in step 1 (`hold::Kind`).**
- [x] **R** Topics: SDK consts, `PluginTopics` bools filled by hand, browser
  `Subs` strings; plugin `log` and browser `log` are different things with
  two `LogLine` types. One `Topic` enum (L).
  **Done: SDK `Topic` (Manifest.subscribe, `PluginTopics::add`, `Topics::wants`; `session::UNIT` gone; products only to `product` subscribers). Not merged: the two `LogLine`s (the browser's is the decoder's structured control log, the plugin's the logger's formatted line, from different pipelines); the browser's parametrised topics (`spectrum:<n>`, `rf:`, `decode:`, `log:<system>`, `platform`) are still strings.**
- [x] **R** `Runtime.state` is a `&'static str` ranked by array position
  though SDK `State` exists; the web matches the strings again.
  **Done (2026-11-29): `Runtime.state`, its notices and `MonitorEvent::PluginHealth` are the SDK's `State`, which gains `Off` and `Starting` and is ordered worst last (the rank array is gone); the web's `PluginState` is one `PLUGIN_STATES` list, checked against `State::ALL` by a protocol test.**
- [x] **R** Start, `renew` and settle each redo part of setup; a renewed
  plugin keeps stale topic demand. One `Plan::of(cfg, manifest)`.
  **Done as `Launch::of(spec, manifest, systems)` (start and renew; settle shares `unset_required`). Partly false: topic demand, formats and the encoder depend on manifests and the audio settings, never on a plugin's settings, so a renewed plugin couldn't keep them stale; what did go stale was `withheld_said`, now reset on adopting a launch.**
- [x] **R** "Needs setting up" answered by the host (`host.rs:801-820`) and
  again by the web (`Plugins.tsx:78-118`).
  **Done for the plugin as a whole: `Runtime.needs` (keys), judged by `Launch` from the config, recording or not, told when it changes; the page shows it. Left in the page: the per-system and per-copy hints (`systemSetUp`, `copySetUp`), which also ask about the plugin's own per-system required fields the host never judges.**
- [x] **V** Unit events fork four ways from the engine (SDK `UnitEvent` with
  a string kind, `LogLine`, the stats registry, MonitorEvents) through three
  different `MessageType` filters. GPS becomes only a log line
  (`session.rs:1499-1506`); the SmartNet emergency reaches plugins and not
  the registry; `UnitAlias` reaches the browser and not plugins. One
  `UnitEvent { what: UnitWhat }` with Position, Alias and Emergency.
  **Done: `Message::unit_what` is the one rule, `Session::unit_event` the one maker; the `unit` topic, the registry (`Registry::unit`), `UnitAffiliated` and `unitAlias` all have it. `EmergencyAlarm` is the emergency (no second variant); `PrivateCall`, `Position`, `Alias`, `Other` added. The control channel log lines stay log lines. A group grant no longer touches the registry; no MonitorEvent for an emergency (none existed).**

### Engine

- [x] **R** Two consumers of `TrackerOut`: `Core::apply_pending`
  (`engine.rs:2346-2494`) and conventional `collect`/`slot_heard`
  (`conventional.rs:1409-1464,1586-1735`), with small differences (live
  audio gate, decrypted flag, tone). One `heard(call, rec, out)` in
  `calls.rs`; each side keeps only its lifecycle.
  **Confirmed, done (step 7, 35809a11): `CallManager::heard(call, rec, samples, frames, now) -> Voiced { changed, patterns, live }` is a call's voice for both (recording, talkers named, tone patterns placed, played live or not); `LiveAudio::of` the one live-audio maker (fail-closed decrypted flag for a call that's gone), `Call::note_cipher` the one cipher rule. The differences: the live gate is now one rule (an encrypted transmission not decrypted isn't played live; a trunked one was); the decrypted flag was the same rule with the call present; the tone (sub-audible) stays conventional FM's (a trunked FM channel's connect tone would read as one). Each side keeps its own lifecycle and batching (conventional routes a run by its tone or codes first, so it gathers before it hears; trunked applies piece by piece). Corpus calls and audio identical.**
- [x] **R** `VoiceSpec` built twice field by field (`engine.rs:1223`,
  `conventional.rs:1338`); trunked hard-codes `subaudible: false`.
  **Done (step 7, 9921eb45): `VoiceSpec::for_channel(kind, rate, t0, freq, squelch, &Decoding)`, `Decoding` (vocoder, receivers, analog tuning, keys, taps) replacing `SysHost`'s four fields; conventional adds `subaudible`, `audio`, `ignore_hz`. `subaudible: false` on trunked is deliberate (SmartNet's connect tone), now said at `for_channel`. Tests' literal specs that set every field on purpose (`tape_file.rs`'s round trip, `p25/synth.rs`) kept.**
- [x] **R** Conventional saves beside the multi-site path
  (`engine.rs:2269-2287`), so it never enters `Recent`; `Held::trim` runs
  twice on the trunked side.
  **Confirmed, done (step 7, ef889471): `Core::save(call, held)` (`MultiSite::conclude` + `save_copies`) for both; `Held::ended` trims once as a copy ends; `save_call` no longer trims. A conventional call is never held by another (`Kept::holds` needs different sites), so nothing it saves changes; corpus identical.**
- [x] **R** Stream sources: `push_audio` is a third copy of the feed loop and
  `(Front, pick)` is matched in five places. Methods on `Front`.
  **Done (step 7, d3ab20c9): `Engine::feed` is the loop (u8, float IQ, audio); `Front::power`, `Front::output`, `Front::open` and `dsp::Samples` replace the matches (conventional power, samples and open; the engine's `level`); the AM watch asks `Front::air()`. Not tested on a real internet stream (the engine tests' streams pass).**
- [x] **R** Taps: one `Streams::sift` (good), two `OnAir` builders (trunked
  patches the unit at emission, not when cut) and five frame-note builders.
  **Checked, left: the frame notes are one SDK type (`AirFrame`) already; P25's two share `air_frame`, and DMR's, NXDN's and ProVoice's fill it from their own encryption state, which is each protocol's own (not a repeat). The trunked `OnAir` takes its unit at emission because a channel's `OnSlot` doesn't follow its call's talker; filling it when cut would mean updating every channel's slot on each call update, and changes which talker a chunk names: left.**

### Radio drivers

- [x] **V/R** The loop preamble (stop, `ctl.apply`, closed, silence) is hand
  copied in eight drivers with eight `SILENT` constants (2, 3 or 10 s);
  `stream.rs` ignores `ctl`. One `sdr::pump(dev, read_block)`; limits as
  named classes.
  **Done (step 4), without hardware: `sdr::pump(sink, stop, ctl, silence, radio, apply, read)` is the loop (RTL-SDR, `rtl_tcp`, Airspy/HydraSDR, bladeRF, HackRF, USRP, SpyServer and SoapySDR use it; each driver's own read, its error words and its way out are as they were); `Silence::BLOCKS` (2 s), `LINK` (3 s), `SLOW` (10 s) replace the eight constants. `stream.rs` is not a read loop (its decoder pulls bytes through `Silence`) and stays as it was: it has no radio to retune or release. Not hardware-proved: HackRF's `Live` now holds `&mut Stream` (a borrow change only).**
- [x] **V/R** Config → gain written four times (start, `live_gain`, tuner
  `read`/`apply`, each driver's `gain()`). One `Source::gain()`.
  **Done for three of the four (step 4): `Source::gain()` (with `Gain`, `Stages`, `Preset`, `SoapyGain` moved to the app's `gain` module); the drivers' `Radio::gain()` are gone (a radio is asked `Sink::asked`: the source's, or the last it was set to while running, as `gain_to` already applied it); `live_gain` takes its value from it; Airspy and HackRF gains come from `AirspyGains::gain` and `hackrf_stages`. Left: the tuner's `GainPlan::point`/`apply` read and write a `Point` of axis values, not a `Gain`, and each driver still applies its own config fields at open (`spawn_source`'s per-kind configuration), which only hardware would prove if changed.**
- [ ] **R** Found radios are two messages with per-kind JSON (`Devices` for
  RTL, `Radios` for the rest); busy only for RTL. One `FoundRadio`.
- [ ] **R** `Caps` remembered by 5 of 8 drivers under five key formats;
  serials formatted four ways. `sink.opened(OpenedRadio, Caps)`.
- [ ] **R** Dropped-sample counting three ways; SoapySDR's `Stamps` is the
  robust one (`soapy.rs:803-891`). Move it to `sdr.rs`.
  **Partly (step 4): `Stamps` (and its tests) moved to `sdr.rs`; every count still reaches the by-kind totals the one way it did (a driver's `dropped` to `Sink`, the queue's `shed`, the clock's unreported). Left: bladeRF and the USRP count their gaps by hand from their timestamps (identical formulae), and a SpyServer by its sequence; moving the first two onto `Stamps` adds its trust learning (the first second's gaps held back, timestamps that don't keep to the samples ignored), which changes what they report on a real radio and wants hardware to judge.**
- [ ] **R** The survey's gain sweep is RTL only with its own rule
  (`trunk-core/src/survey.rs:1473-1536`) beside `GainPlan`. Take candidates
  from the plan.

### Small repeats

- [x] **R** A second Golay(23,12) for DCS (`dsp/inband/subaudible.rs:237-300`)
  beside `p25/fec.rs`. A crate-level `fec` with `max_errors`.
  **Done (step 7, 93e2bba1): DCS decodes through `p25::fec::golay23_decode` (the same code sent backwards; checked equal to the old table over every 23-bit word before it went), keeping its two-bit limit by the result's `errs`; no crate-level move (the P25 module is the code's home and DMR has its own Golay(20,8)). The DCS encoder (`dcs_pattern`) stays: it is the sent word's layout.**
- [x] **R** `Position::new(lat, lon) -> Option` as the one believability
  check (four today). **Done: Position::new(unit, lat, lon, source) (unit != 0, on the globe, not 0,0); dmr/gps, both hytera sites, p25/gps use it; test in position.rs.**
- [x] **R** `fn mhz` five times, learn-by-votes twice (EDACS, LTR), EDACS
  off `ChannelTable`.
  **Done (step 7, a09f3cf3): `trunk_core::mhz` (the five and about a dozen inline formats; P25 and SmartNet message text unchanged, EDACS's now five decimals); `message::Votes` for EDACS and LTR. Left, not a repeat: EDACS off `ChannelTable`: its table lets the air overrule the config (and rewrites the parser's list), `ChannelTable` lets the config stand.**
- [x] **R** Eight frequency formatters in the web showing 4, 5 or 6
  decimals; four frequency parsers still off `hzOf` (`Rolloff.tsx:127`,
  `Identify.tsx:320`, `config.ts:611`, `directoryImport.tsx:80`).
  **Done (step 7, 4d7a8320): shown by `formatMhz` (in `fmt.ts`; `fmt.mhz`, Identify's, Waterfall's and the filename preview's go through it), written into a text field by `mhzCell` (the channel table's and the directory import's own gone); Rolloff, Identify and the RadioReference CSV read through `hzOf`. Left: `mhzShort` (ranges, as short as they go) and the SmartNet import's band plan (`config.ts:581`: Trunk Recorder's spacing is MHz below 1, which `hzOf` would read as MHz up to 10 000).**
- [ ] **R** `simd::both` oracle on 3 of about 9 AVX2 kernels.
  **Left: the kernels are x86_64 only and this Mac can't run them; tests written blind would be unproven.**
- [x] **R** Products sidecar append bypasses `Folder` and fails silently
  (`products.rs:164`); `tape_file.rs` writes with its own errors.
  **Partly true, done (step 7, 1d7eff7f): the sidecar did use `Folder::prepare` and `files::append`, but a failed append was dropped unsaid; `Folder::append` notes it as a call's file. `tape_file.rs` writes through `trunk_app::files`.**
- [x] **R** Filename rule stricter in the browser than in the recorder, two
  token lists (`web/src/filenameFormat.ts`, `trunk-app/src/filename.rs`).
  **Confirmed, done (step 7, d73738ca): `filename::parse` (pieces + problems), `Piece::problem`, `TOKENS`, ported from the editor's rules, through `rules.rs` (`filenameFormat`, `filenamePieceProblem`, `filenameTokens`); the editor's parser, rules and token list are gone. Left: the editor's preview still renders the sample with its own strftime (a preview, not a rule), its palette groups and `TEXT_NOT_ALLOWED` (a typing filter).**
- [ ] **R** `server.rs`: move about 525 lines of auth routes to
  `access/routes.rs` and file serving out; one `blocking()` helper.
  **Left: a move of server and access code, outside step 7's engine and protocols.**

## 3. November 20 tracker

- Largely fixed in passing: "a failed WAV or JSON write drops the call with
  one warning" (now counted, sent as `callDropped`, raises
  `FolderUnwritable`; still half-reported, see above).
- Fixed: `call_takers` and `dispatch` now agree (`may_take`).
- Still open as written: failed store batch only logged; `clean_voice_pct`;
  `TRIGGER_KEYS` omits `peak_db`. Done in step 6: `takes_wav` goes by the manifest (upload-script's must say `["m4a", "wav"]`);
  `result_at` ignores a label that owes none.
- Worse: `Source::label()` identity (26 → 36 sites); `json!` in `session.rs`
  (45 → 55); stringly SDK fields (+ `end_reason`); by-name keys.

## 4. Leave alone

`Watched<S>`/`WatchedSite`, `ChannelTable`, CRCs on `bits`, `Position` and
`Alias` types, `GainPlan`/`Walk`, the one squelch decision and the
`AutoSquelch` learner, `HzRange`/`ScanRange`, tones through wasm,
`sdr::Radio`/`run_with`, `radio::open`, `Silence`, `net.rs`, `radio_picks`,
the Airspy/HydraSDR driver, `Event`, the duplicate rule (`Kept::holds`),
`CallEnd::of`, `CopyTally`, `Crypt`, `Caller`, `Command::needs`,
`ToClient::audience`, `listen_config`'s `shown!`, `api_v1` access,
`reach()`, `files`/`Folder`, `store::Shelf`, `may_take`/`may_have`, the
web's save pipeline, `todo.ts`, `asking.ts`, `setAside.ts`, `counts.ts`,
and "build a system from facts" (now one path). `migrate.rs` got no new
shims.

## 5. Suggested order

1. **Fixes that stand alone** (each small): log and tone lines by
   `SystemId`, failing closed; products out of the archive count; `reach`
   and paths to Control only; `carries_credential`; `"ltr"` in the survey
   list; SoapySDR gain readback; tuner keep by index; the Dropped log line
   says why.
2. **Call outcome**: the SDK type, `Session::lost`, one count, the web's
   label table and a place to show it. Breaks the SDK wire.
3. **Config**: `Config::accept` + `commit_config`, `live_parts`.
4. **Sources**: `SourceId`, then `SourceKind::info()` generated to TS, then
   `Source::gain()` and `sdr::pump`. **Done (see Sources, Identity, Kind descriptors, Radio drivers for what is left).**
5. **Problems list**: thresholds to Rust, store and encoder problems on it,
   the tuner's verdict, api_v1. **Done (see Health and attention for what is left).**
6. **Plugins**: `SystemRef`/`SiteRef` on messages, `About::of`, `owed` set,
   `Outcome::Declined` (done in step 2), `UnitWhat`. Then `Topic`.
7. **Engine and protocols**: `heard()`, `VoiceSpec::for_channel`,
   conventional through the multi-site save, the system-kind descriptor and
   `WatchedDetail`. **Done (see Engine, Kind descriptors and Small repeats for what is left).**

## Open questions

All decided 2026-11-29:

- A failed config save: **keep running the new config** (what `SetConfig` does today); `edit_config` follows in step 3. **Done in step 3.**
- Should `sitesOff` apply to calls and their audio? **No: plugin scope for calls stays per system.**
- Is "lost calls say why" meant to show in the dashboard, or only in Trunk Monitor? **Lost calls show in the dashboard too.**
- Noise verdict on trunked analog: **stays conventional-only** (squelch-started calls).
- Site lock for DMR Tier III and LTR-Net: the engine can check it; **offer it** (step 7, with the system-kind descriptor). **Done in step 7.**
