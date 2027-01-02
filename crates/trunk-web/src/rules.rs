//! The config's rules, for the interface (web/src/rules.ts): the recorder's
//! own ([`trunk_app::config`]), so Setup says what Start will say, places
//! sources where they will go, and reads a config as the recorder reads it.
//! Configs come and go as JSON. Used by the page in both builds (the desktop
//! app's too), not by the engine worker.

use trunk_app::config::{usable_half_width, CopyId, PluginSetup};
use trunk_app::place::{place_sources, Placing, Targets};
use trunk_app::protocol::Caps;
use trunk_app::Config;
use trunk_core::dsp::inband::subaudible::{PrivacyCode, Tone};
use trunk_core::trunk::{Access, ConvMode};
use wasm_bindgen::prelude::*;

/// Every signal tap ([`trunk_recorder_plugin::TAPS`]), as JSON: the settings' list.
#[wasm_bindgen(js_name = signalTaps)]
pub fn signal_taps() -> String {
    serde_json::json!(trunk_core::trunk::taps::TAPS).to_string()
}

/// Every fate of a call (why it wasn't recorded or kept, how it ended) with its label, as JSON
/// ([`trunk_core::trunk::calls::fates`]): the dashboard's one table of them.
#[wasm_bindgen(js_name = callFates)]
pub fn call_fates() -> String {
    serde_json::json!(trunk_core::trunk::calls::fates()).to_string()
}

/// What's wrong with a talkgroup list (numbers, ranges, patterns; JSON strings), as the SDK reads
/// one ([`trunk_recorder_plugin::filter::talkgroup_list`]): "" nothing. Every talkgroup field's check.
#[wasm_bindgen(js_name = talkgroupListProblem)]
pub fn talkgroup_list_problem(json: &str) -> String {
    let list: Vec<String> = serde_json::from_str(json).unwrap_or_default();
    trunk_recorder_plugin::filter::talkgroup_list(&list).err().unwrap_or_default()
}

/// Which of `numbers` a pick of talkgroups (JSON, the SDK's [`trunk_recorder_plugin::Talkgroups`]: a
/// system's `recordTalkgroups`, a plugin's) takes, as the recorder and plugins match them: JSON
/// `{ "picked": [bool], "problem": string | null }`; with a problem, none is told.
#[wasm_bindgen(js_name = talkgroupsPicked)]
pub fn talkgroups_picked(pick_json: &str, numbers: &[u32]) -> String {
    let pick: trunk_recorder_plugin::Talkgroups = serde_json::from_str(pick_json).unwrap_or_default();
    match pick.filter() {
        Ok(f) => serde_json::json!({ "picked": numbers.iter().map(|&n| f.passes(n)).collect::<Vec<_>>(), "problem": null }),
        Err(e) => serde_json::json!({ "picked": [], "problem": e }),
    }
    .to_string()
}

/// A filename format as the recorder reads it ([`trunk_app::filename::parse`]): JSON `{ pieces, problems }`.
#[wasm_bindgen(js_name = filenameFormat)]
pub fn filename_format(format: &str) -> String {
    let (pieces, problems) = trunk_app::filename::parse(format);
    serde_json::json!({ "pieces": pieces, "problems": problems }).to_string()
}

/// What's wrong with one piece of a format (JSON, as [`filename_format`] gives them) on its own: "" nothing.
#[wasm_bindgen(js_name = filenamePieceProblem)]
pub fn filename_piece_problem(piece: &str) -> String {
    serde_json::from_str::<trunk_app::filename::Piece>(piece).ok().and_then(|p| p.problem()).unwrap_or_default()
}

/// The tokens a filename format may use, as JSON.
#[wasm_bindgen(js_name = filenameTokens)]
pub fn filename_tokens() -> String {
    serde_json::json!(trunk_app::filename::TOKENS).to_string()
}

pub(crate) fn read(json: &str) -> Result<Config, String> {
    Config::from_json(json).map_err(|e| format!("Bad config: {e}"))
}

/// A config as the recorder reads it: every setting it lacks at its
/// default, an older one upgraded (`trunk_app::migrate`). JSON
/// `{ config, notes }` (what the upgrade changed), or `{ error }`.
#[wasm_bindgen(js_name = configNormalize)]
pub fn config_normalize(json: &str) -> String {
    match read(json) {
        Ok(c) => serde_json::json!({ "notes": c.notes.clone(), "config": c }).to_string(),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

/// The talkgroup files an older stored config (JSON) held, `{shortName:
/// csv}`: moved out before it is read (the upgrade: [`trunk_app::migrate`]).
#[wasm_bindgen(js_name = configTalkgroups)]
pub fn config_talkgroups(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json).map_or_else(|_| "{}".into(), |v| serde_json::json!(trunk_app::migrate::talkgroups_of(&v)).to_string())
}

/// The unit names files an older stored config (JSON) held, `{shortName:
/// csv}`: moved out before it is read ([`trunk_app::migrate::unit_names_of`]).
#[wasm_bindgen(js_name = configUnitNames)]
pub fn config_unit_names(json: &str) -> String {
    serde_json::from_str::<serde_json::Value>(json).map_or_else(|_| "{}".into(), |v| serde_json::json!(trunk_app::migrate::unit_names_of(&v)).to_string())
}

/// A talkgroup file (Trunk Recorder's CSV, or one saved by a spreadsheet)
/// read as the recorder reads one: JSON `{ talkgroups: [Talkgroup], legacy,
/// skipped, unknownColumns, missing }` (trunk_core::trunk::read_rows).
#[wasm_bindgen(js_name = talkgroupsFromCsv)]
pub fn talkgroups_from_csv(text: &str) -> String {
    serde_json::to_string(&trunk_core::trunk::read_rows(text)).unwrap_or_default()
}

/// Talkgroups (JSON `[Talkgroup]`) as a talkgroup file: Trunk Recorder's
/// headed CSV, with each row's comment and columns of its own.
#[wasm_bindgen(js_name = talkgroupsToCsv)]
pub fn talkgroups_to_csv(json: &str) -> String {
    trunk_core::trunk::rows_csv(&serde_json::from_str::<Vec<trunk_core::trunk::TalkgroupRow>>(json).unwrap_or_default())
}

/// Talkgroups (JSON `[Talkgroup]`) with talkgroup `number` edited as
/// `edit_json` (a `TalkgroupEdit`) says, by `origin_json` (an `Origin`):
/// the same edit the recorder makes for `setTalkgroup`. JSON `[Talkgroup]`.
#[wasm_bindgen(js_name = talkgroupsEdit)]
pub fn talkgroups_edit(json: &str, number: u32, edit_json: &str, origin_json: &str) -> String {
    let mut rows: Vec<trunk_core::trunk::TalkgroupRow> = serde_json::from_str(json).unwrap_or_default();
    let edit: trunk_app::protocol::TalkgroupEdit = serde_json::from_str(edit_json).unwrap_or_default();
    trunk_core::trunk::edit_rows(&mut rows, number, &edit.cells(), &origin(origin_json));
    serde_json::to_string(&rows).unwrap_or_default()
}

fn origin(json: &str) -> trunk_core::trunk::Origin {
    serde_json::from_str(json).unwrap_or_default()
}

/// Rows (JSON) `new_json` in place of `old_json`, as the recorder takes a
/// `setTalkgroups` or `setUnitNames` (`from_json`: its `from`, `at` set;
/// "": none): [`trunk_core::trunk::replace_rows`].
fn replace<R: trunk_core::trunk::NameRow + serde::Serialize + serde::de::DeserializeOwned>(old_json: &str, new_json: &str, from_json: &str) -> String {
    let old: Vec<R> = serde_json::from_str(old_json).unwrap_or_default();
    let new: Vec<R> = serde_json::from_str(new_json).unwrap_or_default();
    let from: Option<trunk_core::trunk::Origin> = serde_json::from_str(from_json).ok();
    serde_json::to_string(&trunk_core::trunk::replace_rows(&old, new, from.as_ref())).unwrap_or_default()
}

/// Talkgroups (JSON) in place of others ([`replace`]).
#[wasm_bindgen(js_name = talkgroupsReplace)]
pub fn talkgroups_replace(old_json: &str, new_json: &str, from_json: &str) -> String {
    replace::<trunk_core::trunk::TalkgroupRow>(old_json, new_json, from_json)
}

/// Radio names (JSON) in place of others ([`replace`]).
#[wasm_bindgen(js_name = unitNamesReplace)]
pub fn unit_names_replace(old_json: &str, new_json: &str, from_json: &str) -> String {
    replace::<trunk_core::trunk::UnitNameRow>(old_json, new_json, from_json)
}

/// A unit names file (Trunk Recorder's unitTagsFile) read as the recorder
/// reads one: JSON `{ unitNames: [UnitName], bad }` (trunk_core::trunk::read_unit_names).
#[wasm_bindgen(js_name = unitNamesFromCsv)]
pub fn unit_names_from_csv(text: &str) -> String {
    serde_json::to_string(&trunk_core::trunk::read_unit_names(text)).unwrap_or_default()
}

/// Radio names (JSON `[UnitName]`) as a unit names file.
#[wasm_bindgen(js_name = unitNamesToCsv)]
pub fn unit_names_to_csv(json: &str) -> String {
    trunk_core::trunk::unit_names_csv(&serde_json::from_str::<Vec<trunk_core::trunk::UnitNameRow>>(json).unwrap_or_default())
}

/// Radio names (JSON `[UnitName]`) with radio `unit` named `name` by
/// `origin_json`: the same edit the recorder makes for `setUnitName`.
#[wasm_bindgen(js_name = unitNamesEdit)]
pub fn unit_names_edit(json: &str, unit: u32, name: &str, origin_json: &str) -> String {
    let mut rows: Vec<trunk_core::trunk::UnitNameRow> = serde_json::from_str(json).unwrap_or_default();
    trunk_core::trunk::edit_unit_names(&mut rows, unit, name, &origin(origin_json));
    serde_json::to_string(&rows).unwrap_or_default()
}

/// A system's radio names as the recorder looks them up: by its rows, in
/// its unit names mode (`"user"`, `"ota"`, `"user_only"`, `"none"`).
#[wasm_bindgen]
pub struct UnitNamer(trunk_core::trunk::UnitTags);

#[wasm_bindgen]
impl UnitNamer {
    #[wasm_bindgen(constructor)]
    pub fn new(unit_names_json: &str, mode: &str) -> UnitNamer {
        let rows: Vec<trunk_core::trunk::UnitNameRow> = serde_json::from_str(unit_names_json).unwrap_or_default();
        UnitNamer(trunk_core::trunk::UnitTags::new(&rows, trunk_core::trunk::UnitTagsMode::from_name(mode)))
    }
    /// Radio `unit`'s name, `heard` the talker alias heard for it, as its calls' talkers are named.
    pub fn name(&self, unit: u32, heard: Option<String>) -> Option<String> {
        trunk_core::trunk::UnitTags::name_heard(Some(&self.0), heard.as_deref(), unit)
    }
}

/// Why Start would refuse this config, or none.
#[wasm_bindgen(js_name = configProblem)]
pub fn config_problem(json: &str) -> Option<String> {
    read(json).map_or_else(Some, |c| c.problem())
}

/// What each conventional row (a JSON list) files a call under when neither it nor the air names
/// a talkgroup ([`trunk_app::config::default_talkgroups`]), as JSON.
#[wasm_bindgen(js_name = defaultTalkgroups)]
pub fn default_talkgroups(channels_json: &str) -> String {
    let channels: Vec<trunk_app::config::Channel> = serde_json::from_str(channels_json).unwrap_or_default();
    serde_json::to_string(&trunk_app::config::default_talkgroups(&channels)).unwrap_or_default()
}

/// Whether two conventional rows (JSON) are one channel ([`trunk_app::config::Channel::shares`]).
#[wasm_bindgen(js_name = channelsShare)]
pub fn channels_share(a_json: &str, b_json: &str) -> bool {
    match (serde_json::from_str::<trunk_app::config::Channel>(a_json), serde_json::from_str::<trunk_app::config::Channel>(b_json)) {
        (Ok(a), Ok(b)) => a.shares(&b),
        _ => false,
    }
}

/// A talkgroup's mode from RadioReference's letter and its encryption (0 none, 1 some, 2 all), or
/// none: not a mode ([`trunk_core::trunk::radioreference_mode`]).
#[wasm_bindgen(js_name = radioReferenceMode)]
pub fn radioreference_mode(letter: &str, enc: u32) -> Option<String> {
    trunk_core::trunk::radioreference_mode(letter, enc)
}

/// A frequency as written ([`trunk_app::channels::hz_of`]): Hz, from MHz under 10 000, else as
/// given; none when not above 0.
#[wasm_bindgen(js_name = hzOf)]
pub fn hz_of(v: f64) -> Option<f64> {
    trunk_app::channels::hz_of(v)
}

/// Ranges of frequencies as typed ("420-450, 851000000-852000000"), each end read as [`hz_of`]
/// reads it ([`trunk_app::channels::ranges_of`]): JSON `{ ranges: [{ loHz, hiHz }], bad: [text] }`.
#[wasm_bindgen(js_name = rangesOf)]
pub fn ranges_of(text: &str) -> String {
    let (ranges, bad) = trunk_app::channels::ranges_of(text);
    serde_json::json!({ "ranges": ranges, "bad": bad }).to_string()
}

/// Why `path` can't be a folder the recorder writes to (it must be a full path), or none:
/// [`trunk_app::config::folder_problem`].
#[wasm_bindgen(js_name = folderProblem)]
pub fn folder_problem(path: &str) -> Option<String> {
    trunk_app::config::folder_problem(path)
}

/// Why its short names don't work (two systems share one, one is empty), or none.
#[wasm_bindgen(js_name = configNameProblem)]
pub fn config_name_problem(json: &str) -> Option<String> {
    read(json).map_or_else(Some, |c| c.name_problem())
}

/// Whether config `json`, edited since `run_json` (the one recording started
/// with), waits for the next Start ([`Config::needs_restart`]): the browser
/// build's worker tells the page so, as the desktop recorder's server does.
#[wasm_bindgen(js_name = configNeedsRestart)]
pub fn config_needs_restart(json: &str, run_json: &str) -> bool {
    matches!((read(json), read(run_json)), (Ok(c), Ok(run)) if c.needs_restart(&run))
}

/// Config `json` with what waits for the next Start put back as `run_json` has it
/// ([`Config::live_parts`]): the browser build's `undoRestart`, as the desktop
/// recorder's. None when either can't be read.
#[wasm_bindgen(js_name = configUndoRestart)]
pub fn config_undo_restart(json: &str, run_json: &str) -> Option<String> {
    let (c, run) = (read(json).ok()?, read(run_json).ok()?);
    serde_json::to_string(&c.live_parts(&run)).ok()
}

/// Where each system's series go ([`Config::series_keys`]): JSON `[{ id, key, sites: [[siteId,
/// key]], channels: [key] }]`, trunked then conventional.
#[wasm_bindgen(js_name = configSeriesKeys)]
pub fn config_series_keys(json: &str) -> String {
    read(json).map_or_else(|_| "[]".into(), |c| serde_json::json!(c.series_keys()).to_string())
}

/// Each source's centre, Hz: as set, or where Start places it (0: nowhere it fits).
#[wasm_bindgen(js_name = configCenters)]
pub fn config_centers(json: &str) -> Vec<f64> {
    read(json).map_or_else(|_| Vec::new(), |c| c.resolved_centers())
}

/// Each source's label and title: JSON `[{ label, title }]`, for showing. The label
/// ([`trunk_app::config::Source::label`], "RTL-SDR SN 200") is the radio it opens; the
/// title ([`trunk_app::config::Source::title`], "Source 2 (Whip)") is what it's called.
/// (A source is told from another by its id, which `receiveOn` and its status name it by.)
#[wasm_bindgen(js_name = configSources)]
pub fn config_sources(json: &str) -> String {
    let named = |c: Config| c.sources.iter().enumerate().map(|(i, s)| serde_json::json!({ "label": s.label(), "title": s.title(i) })).collect::<Vec<_>>();
    read(json).map_or_else(|_| "[]".into(), |c| serde_json::json!(named(c)).to_string())
}

/// Whether config `json`'s storage keeps where talkgroups and radios are heard, by site
/// ([`trunk_app::config::StorageSettings::keeps_sites`]).
#[wasm_bindgen(js_name = configKeepsSites)]
pub fn config_keeps_sites(json: &str) -> bool {
    read(json).is_ok_and(|c| c.storage.keeps_sites())
}

/// The id a source added to config `json` now is given ([`Config::free_source_id`]).
#[wasm_bindgen(js_name = configFreeSourceId)]
pub fn config_free_source_id(json: &str) -> u32 {
    // (As it is: reading it would number the sources a page has added and not numbered yet.)
    serde_json::from_str::<Config>(json).unwrap_or_default().free_source_id().0
}

/// The radios found, as source `i` (-1: a new one, or one to scan with) may be set to them
/// ([`Config::radio_picks`]): `found` JSON, the `radios` message's list ([`FoundRadio`]s: their
/// `kind`, `by` and `id` are read); out `{ radios: [{ unpickable?, first?, at? }], freeSerial?, own? }`.
#[wasm_bindgen(js_name = configRadioPicks)]
pub fn config_radio_picks(json: &str, i: i32, found: &str) -> String {
    let found: Vec<trunk_app::protocol::FoundRadio> = serde_json::from_str(found).unwrap_or_default();
    let c = read(json).unwrap_or_default();
    serde_json::json!(c.radio_picks(usize::try_from(i).ok(), &found)).to_string()
}

/// The source each frequency the config lists is received on, as the engine
/// will choose it ([`Config::receivers`]): JSON `[{ system, hz, source }]`
/// (`source` null: none it may be received on reaches it).
#[wasm_bindgen(js_name = configReceivers)]
pub fn config_receivers(json: &str) -> String {
    read(json).map_or_else(|_| "[]".into(), |c| serde_json::json!(c.receivers()).to_string())
}

/// Where to tune each source ([`trunk_app::place::place_sources`], as Start
/// places auto sources). JSON in `{ sources: [{ rateHz, guardHz?, fixedHz? }],
/// targets: { groups: [{ channels: [{ hz, weight }], need?: [hz], pins? }] } }`; out a centre
/// (Hz) or null per source.
#[wasm_bindgen(js_name = placeSources)]
pub fn place_sources_js(json: &str) -> String {
    #[derive(serde::Deserialize)]
    struct Ask {
        sources: Vec<Placing>,
        targets: Targets,
    }
    let Ok(a) = serde_json::from_str::<Ask>(json) else { return "[]".into() };
    serde_json::json!(place_sources(&a.sources, &a.targets)).to_string()
}

/// Better centres and rates for the sources than they have ([`trunk_app::config::Config::advice`]):
/// `found` a JSON array, what each source's radio said it is (a found radio's `caps`, or null); `heard`
/// JSON `{ <shortName>: [{ hz, weight }] }`, what each system was heard on (its calls). Out the
/// advice's JSON, or `null` when there's none.
#[wasm_bindgen(js_name = configAdvice)]
pub fn config_advice(json: &str, found: &str, heard: &str) -> String {
    let found: Vec<Option<trunk_app::rates::Rates>> = serde_json::from_str::<Vec<Option<Caps>>>(found).unwrap_or_default().into_iter().map(|c| c.and_then(|c| c.rates)).collect();
    let heard: trunk_app::config::Heard = serde_json::from_str(heard).unwrap_or_default();
    read(json).ok().and_then(|c| c.advice(&found, &heard)).map_or_else(|| "null".into(), |a| serde_json::json!(a).to_string())
}

/// What a radio said it runs at, from what it said it is (`caps`, a found radio's [`Caps`] JSON; "" or `null`: not known).
fn found_rates(caps: &str) -> Option<trunk_app::rates::Rates> {
    serde_json::from_str::<Option<Caps>>(caps).ok().flatten().and_then(|c| c.rates)
}

/// The rates a source of kind `kind` may run at ([`trunk_app::rates::offered`]): its radio's
/// (`found`, its [`Caps`] JSON), else its kind's, the usual first.
#[wasm_bindgen(js_name = sourceRates)]
pub fn source_rates(kind: &str, found: &str) -> Vec<u32> {
    trunk_app::config::SourceInfo::of(kind).map_or_else(Vec::new, |k| trunk_app::rates::offered(k, found_rates(found).as_ref()))
}

/// The inputs a source of kind `kind` picks from, by number (a HydraSDR's); none for the others.
#[wasm_bindgen(js_name = sourceInputs)]
pub fn source_inputs(kind: &str) -> Vec<String> {
    if kind == "hydrasdr" { trunk_app::config::HYDRASDR_INPUTS.map(String::from).to_vec() } else { vec![] }
}

/// The channel a carrier heard at `hz` is on, whole Hz ([`trunk_app::found::channel_hz`]).
#[wasm_bindgen(js_name = channelHz)]
pub fn channel_hz(hz: f64) -> f64 {
    trunk_app::found::channel_hz(hz)
}

/// The key of the license on `hz` in a system's `fcc` ([`trunk_app::config::fcc_key`]).
#[wasm_bindgen(js_name = fccKey)]
pub fn fcc_key(hz: f64) -> String {
    trunk_app::config::fcc_key(hz)
}

/// What to look licenses up for ([`trunk_app::licenses::of_signals`]): the monitored system's `controls`, Hz, then
/// the signals found (JSON, the `found` message's): JSON `[{ freqHz, widthHz? }]`.
#[wasm_bindgen(js_name = licenseSignals)]
pub fn license_signals(controls: &[f64], found: &str) -> String {
    serde_json::json!(trunk_app::licenses::of_signals(controls, serde_json::from_str::<Vec<trunk_app::found::Reading>>(found).unwrap_or_default())).to_string()
}

/// The kinds of signal the survey can listen to ([`trunk_core::identify::Kind::monitored`]), JSON.
#[wasm_bindgen(js_name = monitoredKinds)]
pub fn monitored_kinds() -> String {
    use trunk_core::identify::Kind;
    serde_json::json!(Kind::ALL.into_iter().filter(|k| k.monitored()).collect::<Vec<_>>()).to_string()
}

/// Each kind of signal's kind of system, and whether it is a site's control channel
/// ([`trunk_core::identify::Kind::system`]): JSON `{ kind: [system, control] | null }`.
#[wasm_bindgen(js_name = signalSystems)]
pub fn signal_systems() -> String {
    use trunk_core::identify::Kind;
    serde_json::Value::Object(Kind::ALL.into_iter().map(|k| (k.as_str().to_string(), serde_json::json!(k.system()))).collect()).to_string()
}

/// Whether a source of kind `from` (an [`trunk_core::trunk::OriginKind`]'s name) may name what is `named` already, by
/// `was` (an `Origin`, JSON; "": not known): [`trunk_core::trunk::may_name`].
#[wasm_bindgen(js_name = mayName)]
pub fn may_name(named: bool, was: &str, from: &str) -> bool {
    let was: Option<trunk_core::trunk::Origin> = serde_json::from_str(was).ok();
    trunk_core::trunk::OriginKind::from_name(from).is_some_and(|from| trunk_core::trunk::may_name(named, was.as_ref(), from))
}

/// A site's name from somewhere else as a config keeps one ([`trunk_app::config::clean_site_name`]).
#[wasm_bindgen(js_name = cleanSiteName)]
pub fn clean_site_name(name: &str) -> String {
    trunk_app::config::clean_site_name(name)
}

/// `want` as a name for a new site of system `system` (JSON, in config `json` or not yet) that Start takes
/// ([`Config::free_site_name`]).
#[wasm_bindgen(js_name = configFreeSiteName)]
pub fn config_free_site_name(json: &str, system: &str, want: &str, sep: &str) -> String {
    read(json).unwrap_or_default().free_site_name(&serde_json::from_str(system).unwrap_or_default(), None, want, sep)
}

/// Whether two identities (JSON) of one system may be one site ([`trunk_core::trunk::Identity::same_site`]).
#[wasm_bindgen(js_name = siteAgrees)]
pub fn site_agrees(a: &str, b: &str) -> bool {
    let id = |x: &str| serde_json::from_str(x).map(|s| trunk_core::trunk::Identity::of_site(&s)).unwrap_or_default();
    id(a).same_site(&id(b))
}

/// Which of system `system`'s (JSON) sites, by place, each of `listed` (JSON `[ListedSite]`) is, null: none of them
/// ([`trunk_app::sites::sites_listed`]). `heard`: JSON `[[siteId, identity]]`, what the sites running say of themselves.
#[wasm_bindgen(js_name = sitesListed)]
pub fn sites_listed(system: &str, heard: &str, listed: &str) -> String {
    let heard: Vec<(trunk_core::trunk::SiteId, trunk_recorder_plugin::SiteIdentity)> = serde_json::from_str(heard).unwrap_or_default();
    let listed: Vec<trunk_app::sites::ListedSite> = serde_json::from_str(listed).unwrap_or_default();
    serde_json::json!(trunk_app::sites::sites_listed(&serde_json::from_str(system).unwrap_or_default(), &heard.into_iter().collect(), &listed)).to_string()
}

/// Where a site heard belongs among `systems` (JSON), of kind `kind`: JSON `[system, site | null]` by place, or null: a
/// system that isn't there ([`trunk_app::sites::home_of`]). `heard` as [`sites_listed`]'s; `site`: JSON `ListedSite`.
#[wasm_bindgen(js_name = homeOf)]
pub fn home_of(systems: &str, heard: &str, kind: &str, site: &str) -> String {
    let heard: Vec<(trunk_core::trunk::SiteId, trunk_recorder_plugin::SiteIdentity)> = serde_json::from_str(heard).unwrap_or_default();
    let systems: Vec<trunk_app::config::System> = serde_json::from_str(systems).unwrap_or_default();
    let home = serde_json::from_value(kind.into()).ok().and_then(|kind| trunk_app::sites::home_of(&systems, &heard.into_iter().collect(), kind, &serde_json::from_str(site).unwrap_or_default()));
    serde_json::json!(home).to_string()
}

/// What a system's (JSON) sites need filled in before it can be recorded, the first that does
/// ([`trunk_app::config::Site::lacks`]).
#[wasm_bindgen(js_name = systemLacks)]
pub fn system_lacks(system: &str) -> Option<String> {
    let sys: trunk_app::config::System = serde_json::from_str(system).ok()?;
    sys.sites.iter().filter(|s| s.enabled).find_map(|s| s.lacks(&sys))
}

/// SmartNet's fixed band plan for a site on control channels `ccs` (Hz), rebanded or a splinter one:
/// [`trunk_core::smartnet::plan::fixed_plan`].
#[wasm_bindgen(js_name = smartnetFixedPlan)]
pub fn smartnet_fixed_plan(ccs: &[f64], rebanded: bool, splinter: bool) -> Option<String> {
    trunk_core::smartnet::plan::fixed_plan(ccs, rebanded, splinter).map(str::to_string)
}

/// The systems' ids of config `json` as the recorder numbers them ([`Config::assign_system_ids`]): JSON
/// `{ systems, conventional, next }`; none: it isn't a config.
#[wasm_bindgen(js_name = configSystemIds)]
pub fn config_system_ids(json: &str) -> Option<String> {
    let c = read(json).ok()?;
    let (systems, conventional): (Vec<_>, Vec<_>) = (c.systems.iter().map(|s| s.id).collect(), c.conventional.iter().map(|v| v.id).collect());
    Some(serde_json::json!({ "systems": systems, "conventional": conventional, "next": c.next_system_id }).to_string())
}

/// Whose a frequency is, and where a channel goes, by config `json`: made once for a config, asked for each signal.
#[wasm_bindgen]
pub struct Owners(Config);

#[wasm_bindgen]
impl Owners {
    #[wasm_bindgen(constructor)]
    pub fn new(json: &str) -> Owners {
        Owners(read(json).unwrap_or_default())
    }
    /// Whose `hz` is already ([`Config::owner_of`]): JSON `{ shortName, control }`, or none.
    #[wasm_bindgen(js_name = ownerOf)]
    pub fn owner_of(&self, hz: f64) -> Option<String> {
        self.0.owner_of(hz).map(|o| serde_json::json!(o).to_string())
    }
    /// The trunked system signal `reading` (JSON) may be of ([`Config::maybe_of`]), its short name: `heard` JSON
    /// `[[systemId, [identity]]]`, what each running system's sites said of themselves.
    #[wasm_bindgen(js_name = maybeOf)]
    pub fn maybe_of(&self, reading: &str, heard: &str) -> Option<String> {
        let heard: Vec<(trunk_app::config::SystemId, Vec<trunk_recorder_plugin::SiteIdentity>)> = serde_json::from_str(heard).unwrap_or_default();
        self.0.maybe_of(&serde_json::from_str(reading).ok()?, &heard.into_iter().collect()).map(|s| s.short_name.clone())
    }
    /// The conventional system, by place, that `channels` (JSON) go in, not `from`; none: a new one ([`Config::channel_home`]).
    #[wasm_bindgen(js_name = channelHome)]
    pub fn channel_home(&self, channels: &str, from: Option<usize>) -> Option<usize> {
        self.0.channel_home(&serde_json::from_str::<Vec<_>>(channels).unwrap_or_default(), from)
    }
    /// What of conventional system `k` the radios can't receive with the rest of it, Hz ([`Config::channels_missed`]).
    #[wasm_bindgen(js_name = channelsMissed)]
    pub fn channels_missed(&self, k: usize) -> Vec<f64> {
        self.0.conventional.get(k).map(|v| self.0.channels_missed(v, &[])).unwrap_or_default()
    }
    /// Whether `channels` (JSON) fit in conventional system `k` ([`Config::channels_fit`]).
    #[wasm_bindgen(js_name = channelsFit)]
    pub fn channels_fit(&self, k: usize, channels: &str) -> bool {
        k >= self.0.conventional.len() || self.0.channels_fit(k, &serde_json::from_str::<Vec<_>>(channels).unwrap_or_default())
    }
    /// Whether conventional system `k` can be recorded beside what else is on ([`Config::records_beside`]).
    #[wasm_bindgen(js_name = recordsBeside)]
    pub fn records_beside(&self, k: usize) -> bool {
        k >= self.0.conventional.len() || self.0.records_beside(k)
    }
}

/// What copy `copy` of plugin `id` goes by in delay rules, problems and its data folder ([`CopyId::label`]).
#[wasm_bindgen(js_name = copyLabel)]
pub fn copy_label(id: &str, copy: u32) -> String {
    CopyId(copy).label(id)
}

/// A label's plugin and copy ([`CopyId::parse`]): JSON `{ id, copy }`.
#[wasm_bindgen(js_name = parseLabel)]
pub fn parse_label(label: &str) -> String {
    let (id, copy) = CopyId::parse(label);
    serde_json::json!({ "id": id, "copy": copy }).to_string()
}

/// A plugin as the config starts it, one copy, off ([`PluginSetup`]'s default), as JSON.
#[wasm_bindgen(js_name = newPluginSetup)]
pub fn new_plugin_setup() -> String {
    serde_json::json!(PluginSetup::default()).to_string()
}

/// A plugin's setup (JSON) with another copy, named `name` ([`PluginSetup::add_copy`]): JSON `{ setup, copy }`, its number.
#[wasm_bindgen(js_name = addCopy)]
pub fn add_copy(setup_json: &str, name: &str) -> String {
    let mut setup: PluginSetup = serde_json::from_str(setup_json).unwrap_or_default();
    let copy = setup.add_copy(name);
    serde_json::json!({ "setup": setup, "copy": copy }).to_string()
}

/// A config (JSON) without what names a copy of a plugin it no longer has ([`Config::drop_gone_copies`],
/// as the recorder takes any edit), or none if it can't be read.
#[wasm_bindgen(js_name = configDropGoneCopies)]
pub fn config_drop_gone_copies(json: &str) -> Option<String> {
    let mut c = read(json).ok()?;
    c.drop_gone_copies();
    serde_json::to_string(&c).ok()
}

/// Some system that records names encryption keys, so a call may be decrypted ([`Config::has_keys`]).
#[wasm_bindgen(js_name = configHasKeys)]
pub fn config_has_keys(json: &str) -> bool {
    read(json).is_ok_and(|c| c.has_keys())
}

/// What a plugin subscribed to `topics` (JSON, their names) takes ([`trunk_app::plugins::Takes`]): JSON `{ decrypted, delayed }`.
#[wasm_bindgen(js_name = pluginTakes)]
pub fn plugin_takes(topics: &str) -> String {
    let topics: Vec<trunk_recorder_plugin::Topic> = serde_json::from_str(topics).unwrap_or_default();
    serde_json::json!(trunk_app::plugins::Takes::of(&topics)).to_string()
}

/// Whether version `a` is newer than `b` ([`trunk_app::versions::newer`]).
#[wasm_bindgen(js_name = newerVersion)]
pub fn newer_version(a: &str, b: &str) -> bool {
    trunk_app::versions::newer(a, b)
}

/// A config's delay rules ([`trunk_app::delay::Delays`]), read once for every plugin and system asked of.
#[wasm_bindgen]
pub struct DelayRules(Config, trunk_app::delay::Delays);

#[wasm_bindgen]
impl DelayRules {
    #[wasm_bindgen(constructor)]
    pub fn new(json: &str) -> DelayRules {
        let c = read(json).unwrap_or_default();
        let delays = trunk_app::delay::Delays::of(&c);
        DelayRules(c, delays)
    }
    /// What they come to for the plugin copy `label` on `system` (its short name): JSON
    /// [`trunk_app::delay::InEffect`]; none for a system the config hasn't.
    #[wasm_bindgen(js_name = inEffect)]
    pub fn in_effect(&self, label: &str, system: &str) -> Option<String> {
        let id = self.0.id_of(system)?;
        serde_json::to_string(&self.1.in_effect(label, id)).ok()
    }
}

/// Whether the radio (`found`, its [`Caps`] JSON) runs at `hz`: true when it didn't say.
#[wasm_bindgen(js_name = rateOk)]
pub fn rate_ok(hz: f64, found: &str) -> bool {
    found_rates(found).is_none_or(|r| r.allows(hz))
}

/// `hz` if the radio (`found`) runs at it or didn't say, else the nearest it does ([`trunk_app::rates::Rates::nearest`]).
#[wasm_bindgen(js_name = rateFor)]
pub fn rate_for(hz: f64, found: &str) -> f64 {
    found_rates(found).map_or(hz, |r| r.nearest(hz))
}

/// How far from a source's centre a channel may be, Hz.
#[wasm_bindgen(js_name = usableHalfWidth)]
pub fn usable_half_width_js(rate_hz: f64, guard_hz: f64) -> f64 {
    usable_half_width(rate_hz, guard_hz)
}

/// A conventional channel CSV read: JSON `{ channels, notes }`, or `{ error }`.
#[wasm_bindgen(js_name = channelsParse)]
pub fn channels_parse(text: &str) -> String {
    match trunk_app::channels::parse(text) {
        Ok(p) => serde_json::json!({ "channels": p.channels, "notes": p.notes }).to_string(),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

/// Conventional channels (JSON, a list) as the CSV [`channels_parse`] reads back.
#[wasm_bindgen(js_name = channelsWrite)]
pub fn channels_write(json: &str) -> String {
    serde_json::from_str::<Vec<trunk_app::config::Channel>>(json).map_or_else(|_| String::new(), |c| trunk_app::channels::write(&c))
}

/// Each conventional mode and what a row of it can say ([`ConvMode`]'s questions), in the order Setup
/// lists them: JSON `[{ mode, name, codeName?, takesCode, matchesTalkgroup, airNamesTalkgroup, analog,
/// analogReceiver, hasFm, slotted }]`.
/// Where a source's samples can be lost (the status's `lost`, trunk-app's LossKind), for the
/// dashboard to say as the log does: JSON `[{ kind, label, cause }]`.
#[wasm_bindgen(js_name = lossKinds)]
pub fn loss_kinds() -> String {
    let kinds: Vec<_> = trunk_app::protocol::LossKind::ALL.iter().map(|&k| serde_json::json!({ "kind": k, "label": k.label(), "cause": k.cause() })).collect();
    serde_json::to_string(&kinds).unwrap_or_default()
}

#[wasm_bindgen(js_name = convModes)]
pub fn conv_modes() -> String {
    let modes: Vec<_> = ConvMode::ALL
        .iter()
        .map(|&m| {
            serde_json::json!({
                "mode": m, "name": m.name(), "codeName": m.code_name(), "takesCode": m.takes_code(),
                "matchesTalkgroup": m.matches_talkgroup(), "airNamesTalkgroup": m.air_names_talkgroup(), "analog": m.analog(),
                "analogReceiver": m.has_analog_receiver(), "hasFm": m.has_fm(), "slotted": m.slotted(),
            })
        })
        .collect();
    serde_json::Value::from(modes).to_string()
}

/// A row's Code column for `mode` as the recorder reads it ([`Access::parse`]), split into its parts
/// ([`Access::parts`]): JSON `{ code, slot?, matchTalkgroup? }`, or `{ error }`.
#[wasm_bindgen(js_name = accessParse)]
pub fn access_parse(mode: &str, text: &str) -> String {
    let Some(mode) = ConvMode::parse(mode) else { return serde_json::json!({ "error": format!("unknown mode `{mode}`") }).to_string() };
    match Access::parse(mode, text) {
        Ok(a) => access_json(a),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

/// A CTCSS tone or DCS code, written any way a channel's Code may be ([`Tone::parse`]), as it's
/// shown ([`Tone::label`]: `151.4 Hz`, `D023N`), and on `freq_hz` what FRS/GMRS radios call it
/// ([`Tone::privacy_code`]): JSON `{ text, privacy?: { code, motorola } }`. As written when it
/// isn't one.
#[wasm_bindgen(js_name = toneLabel)]
pub fn tone_label(code: &str, freq_hz: f64) -> String {
    let Ok(Some(tone)) = Tone::parse(code) else { return serde_json::json!({ "text": code }).to_string() };
    let privacy = tone.privacy_code(freq_hz).map(|p| match p {
        PrivacyCode::Any(n) => serde_json::json!({ "code": n, "motorola": false }),
        PrivacyCode::Motorola(n) => serde_json::json!({ "code": n, "motorola": true }),
    });
    serde_json::json!({ "text": tone.label(), "privacy": privacy }).to_string()
}

/// Whether two rows of `mode` (each `{ code, slot?, matchTalkgroup? }`) record the same transmissions
/// ([`Access::same`]: a DCS code and its alias too). A row that doesn't read is the same as none.
#[wasm_bindgen(js_name = accessSame)]
pub fn access_same(mode: &str, a_json: &str, b_json: &str) -> bool {
    let Some(mode) = ConvMode::parse(mode) else { return false };
    let read = |json: &str| {
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let n = |k: &str| v[k].as_u64();
        Access::join(mode, v["code"].as_str().unwrap_or(""), n("slot").map(|s| s as u8), n("matchTalkgroup").map(|t| t as u32)).ok().flatten()
    };
    match (read(a_json), read(b_json)) {
        (Some(a), Some(b)) => a.same(b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

/// `{ code, slot?, matchTalkgroup? }` for what a row records (none: `{ code: "" }`).
fn access_json(a: Option<Access>) -> String {
    let (code, slot, tg) = a.map_or((String::new(), None, None), Access::parts);
    let mut v = serde_json::json!({ "code": code });
    if let Some(s) = slot {
        v["slot"] = s.into();
    }
    if let Some(t) = tg {
        v["matchTalkgroup"] = t.into();
    }
    v.to_string()
}

/// What's wrong with a signal (JSON, the config's `signals` entry), or none.
#[wasm_bindgen(js_name = signalProblem)]
pub fn signal_problem(json: &str) -> Option<String> {
    serde_json::from_str::<trunk_app::config::SignalDef>(json).map_or_else(|e| Some(e.to_string()), |d| d.problem())
}

/// What the recorder counts as a signal (JSON): how near its tones have to
/// be, and what other paging codes that takes in.
#[wasm_bindgen(js_name = signalNote)]
pub fn signal_note(json: &str) -> String {
    use trunk_core::dsp::inband::{pattern::PatternKind, signal::tolerance_note};
    let Ok(d) = serde_json::from_str::<trunk_app::config::SignalDef>(json) else { return String::new() };
    if *d.pattern == PatternKind::Other {
        return String::new();
    }
    tolerance_note(*d.pattern, &d.tones_hz.iter().map(|&f| f as f32).collect::<Vec<_>>(), d.knox, d.extra_tolerance_pct as f32)
}

/// A signal (JSON) in words, as the recorder logs a pattern heard: "two-tone
/// 313 → 1642 Hz", "KNOX 0123", "Morse WRV713 (990 Hz)"; without `kind`,
/// less the kind ("313 → 1642 Hz"). "": not a pattern.
#[wasm_bindgen(js_name = signalText)]
pub fn signal_text(json: &str, kind: bool) -> String {
    use trunk_core::dsp::inband::pattern::{describe, describe_detail, PatternKind};
    let Ok(d) = serde_json::from_str::<trunk_app::config::SignalDef>(json) else { return String::new() };
    let k = *d.pattern;
    if k == PatternKind::Other {
        return String::new();
    }
    let f32s = |v: &[f64]| v.iter().map(|&x| x as f32).collect::<Vec<_>>();
    let (hz, lengths) = (f32s(&d.tones_hz), f32s(&d.lengths_s));
    if kind { describe(k, &hz, &lengths, &d.digits, d.knox, 0, None) } else { describe_detail(k, &hz, &lengths, &d.digits, 0, None) }
}

/// A signal's id made from what people call it ("Norwalk EMS page" → NORWALK_EMS_PAGE).
#[wasm_bindgen(js_name = signalId)]
pub fn signal_id(text: &str) -> String {
    trunk_app::config::SignalDef::id_from(text)
}

/// What a tone pattern sounds like (JSON `{ pattern, tones, lengths, digits,
/// knox, cycles }`, as the call JSON's `tone_patterns` and the tones log have
/// it), step by step: JSON `[{ hz: [..], s }]`.
#[wasm_bindgen(js_name = toneSteps)]
pub fn tone_steps(json: &str) -> String {
    use trunk_core::dsp::inband::pattern::steps;
    let Ok(p) = serde_json::from_str::<trunk_recorder_plugin::TonePattern>(json) else { return "[]".into() };
    let f32s = |v: &[f64]| v.iter().map(|&x| x as f32).collect::<Vec<_>>();
    let out: Vec<serde_json::Value> = steps(p.pattern, &f32s(&p.tones), &f32s(&p.lengths), &p.digits, p.knox, p.cycles).into_iter().map(|s| serde_json::json!({ "hz": s.hz, "s": s.s })).collect();
    serde_json::Value::from(out).to_string()
}
