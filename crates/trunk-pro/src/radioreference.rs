//! RadioReference's database web service (api.radioreference.com/soap2, SOAP):
//! a trunked system's talkgroups and sites, read with the user's own
//! RadioReference premium login, as RadioReference asks of every user of it
//! (#138: RadioReference agreed that what's built from it may be shared). Asked
//! only when the user does something (signs in, finds or updates a system), or
//! once a day for a system set to keep updated ([`keep_updated`]).
//!
//! The login is kept in the data folder (`radioreference-login.json`, its
//! owner's alone) and never sent to an interface: an interface is told only
//! whose it is ([`Account`]). The app key RadioReference issued Trunk Recorder
//! Pro is built into official builds (`TRP_RADIOREFERENCE_APP_KEY`); a build
//! without one takes the user's own, with the login.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use trunk_app::backoff::{Backoff, Every};
use trunk_app::config::{Channel, Config, RadioReferenceChannels, RadioReferenceLink};
use trunk_app::protocol::ToClient;
use trunk_app::radioreference::{Account, Found, Preview, RrFreq, RrSite, RrSysId, RrSystem, Status, Updated};
use trunk_app::saving::Kind;
use trunk_core::trunk::{Origin, OriginKind, SiteId, SystemId, Talkgroup, TalkgroupRow};
use trunk_recorder_plugin::{Problem, Service, SiteIdentity};

use crate::db::Db;
use crate::http;
use crate::runtime::{publish, Ctx};

const ENDPOINT: &str = "https://api.radioreference.com/soap2/";
const NS: &str = "http://api.radioreference.com/soap2";
/// The app key RadioReference issued Trunk Recorder Pro, given to official builds by CI.
const APP_KEY: Option<&str> = option_env!("TRP_RADIOREFERENCE_APP_KEY");
/// A system kept updated is taken again a day after it was last taken; sooner when that failed
/// (RadioReference down, its login expired): 5 min, doubling each time, up to 6 h.
const UPDATES: Every = Every::new(Duration::from_secs(24 * 3600), Backoff::doubling(Duration::from_secs(5 * 60), Duration::from_secs(6 * 3600)));

/// A RadioReference login: the user's own (premium) account, and an app key when this
/// build has none.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Login {
    pub username: String,
    pub password: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app_key: String,
    /// Until when it's premium, as RadioReference said at sign-in.
    pub premium_until: String,
}

impl Login {
    /// The app key a request carries: this build's, else the login's.
    fn app_key(&self) -> &str {
        match APP_KEY.filter(|k| !k.is_empty()) {
            Some(k) => k,
            None => &self.app_key,
        }
    }
}

/// Whether this build has RadioReference's app key (none: the user gives one with their login).
pub fn has_app_key() -> bool {
    APP_KEY.is_some_and(|k| !k.is_empty())
}

fn login_path() -> PathBuf {
    crate::paths::data_dir().join("radioreference-login.json")
}

/// The login kept (none: signed out).
pub fn login() -> Option<Login> {
    let l: Login = serde_json::from_str(&std::fs::read_to_string(login_path()).ok()?).ok()?;
    (!l.username.is_empty()).then_some(l)
}

/// Keep `l` (its owner's alone).
pub fn keep_login(l: &Login) -> Result<(), String> {
    trunk_app::files::write_private(&login_path(), serde_json::to_string(l).unwrap_or_default()).map_err(|p| p.to_string())
}

/// Sign out: the login is forgotten.
pub fn forget_login() -> Result<(), String> {
    trunk_app::files::remove_file(&login_path()).map_err(|p| format!("Couldn't forget the RadioReference login. {p}"))
}

/// Who `login` is, if RadioReference takes it (a sign-in's check).
pub fn account(login: &Login) -> Result<Account, String> {
    parse_account(&call(login, "getUserData", &[])?)
}

/// The RadioReference systems with System ID `sys_id` (P25's, SmartNet's).
pub fn systems_with_sysid(login: &Login, sys_id: u16) -> Result<Vec<Found>, String> {
    parse_found(&call(login, "getTrsBySysid", &[("sysid", "string", format!("{sys_id:X}"))])?)
}

/// RadioReference system `sid`: its details (what kind it is: [`kind_of`]), sites, talkgroup
/// categories and talkgroups.
pub fn system(login: &Login, sid: u32) -> Result<RrSystem, String> {
    let id = [("sid", "int", sid.to_string())];
    let (mut sys, s_type, s_flavor) = parse_details(&call(login, "getTrsDetails", &id)?)?;
    sys.sid = sid;
    // What its numbers mean, in RadioReference's words (not needed to take its names).
    let words = |op: &str, n: u32, field: &str| call(login, op, &[("id", "int", n.to_string())]).ok().map(|t| described(&t, s_type, s_flavor, field)).unwrap_or_default();
    let flavor = words("getTrsFlavor", s_flavor, "sFlavorDescr");
    sys.rr_type = [words("getTrsType", s_type, "sTypeDescr"), flavor].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
    (sys.kind, sys.nxdn_type) = kind_of(&sys.rr_type);
    sys.sites = parse_sites(&call(login, "getTrsSites", &id)?)?;
    let cats = parse_categories(&call(login, "getTrsTalkgroupCats", &id)?)?;
    let all = [("sid", "int", sid.to_string()), ("tgCid", "int", "0".into()), ("tgTag", "int", "0".into()), ("tgDec", "int", "0".into())];
    sys.talkgroups = parse_talkgroups(&call(login, "getTrsTalkgroups", &all)?, &cats)?.into_iter().map(|r| r.tg).collect();
    Ok(sys)
}

/// The recorder's kind of system (and NXDN's type) a RadioReference system is, by its type's
/// and flavor's words ("Project 25 Phase II", "Motorola Type II Smartzone", "DMR · Capacity
/// Plus", "NXDN · Type-D"). None: one this recorder doesn't record (MPT 1327, iDEN, OpenSky…),
/// or doesn't know by those words: the user says.
pub fn kind_of(words: &str) -> (Option<String>, Option<String>) {
    let w = words.to_lowercase();
    let has = |xs: &[&str]| xs.iter().any(|x| w.contains(x));
    let kind = if has(&["tetra"]) {
        "tetra"
    } else if has(&["nxdn", "nexedge", "idas"]) {
        "nxdn"
    } else if has(&["dmr", "capacity plus", "capacity max", "connect plus", "linked capacity", "mototrbo", "xpt"]) {
        "dmr"
    } else if has(&["edacs", "provoice"]) {
        "edacs"
    } else if has(&["ltr", "passport"]) {
        "ltr"
    } else if has(&["project 25", "apco", "p25"]) && !has(&["motorola type"]) {
        "p25"
    } else if has(&["motorola", "smartnet", "smartzone"]) {
        "smartnet"
    } else {
        return (None, None);
    };
    let nxdn_type = (kind == "nxdn").then(|| if has(&["type-d", "type d"]) { "typeD" } else if has(&["type-c", "type c"]) { "typeC" } else { "" }).filter(|t| !t.is_empty());
    (Some(kind.into()), nxdn_type.map(Into::into))
}

/// A system for the interface to add (it shows it first, its sites to pick): RadioReference
/// system `sid`, with the login kept.
pub fn to_add(sid: u32) -> Result<RrSystem, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    match SHOWN.lock().unwrap().as_ref().and_then(|s| s.of(sid)) {
        Some(rr) => Ok(rr),
        None => system(&login, sid),
    }
}

/// The system the last preview showed, and when: what an update soon after takes, so it does
/// what was shown (and doesn't ask for all of it again).
struct Shown {
    at: Instant,
    rr: RrSystem,
}

impl Shown {
    /// It, if it's system `sid` and was shown lately.
    fn of(&self, sid: u32) -> Option<RrSystem> {
        (self.rr.sid == sid && self.at.elapsed() < SHOWN_FOR).then(|| self.rr.clone())
    }
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
const SHOWN_FOR: Duration = Duration::from_secs(600);

// ── The recorder's side: what's kept of it, and what it's asked ──

/// What a system takes from RadioReference.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// A trunked system: RadioReference system `sid`'s talkgroups, and its sites' names.
    System(u32),
    /// A conventional system: these subcategories' channels.
    Subcats(Vec<u32>),
}

impl Link {
    /// An update of it, nothing said of it yet.
    fn updated(&self) -> Updated {
        match self {
            Link::System(sid) => Updated { sid: *sid, ..Default::default() },
            Link::Subcats(s) => Updated { subcats: s.clone(), ..Default::default() },
        }
    }

    /// Whether `u` is an update of it, not of what the system was linked to before.
    fn is_of(&self, u: &Updated) -> bool {
        let mine = self.updated();
        (mine.sid, mine.subcats) == (u.sid, u.subcats.clone())
    }
}

/// A system linked to RadioReference in the config.
struct Linked {
    id: SystemId,
    link: Link,
    keep_updated: bool,
}

/// The subcategories of `subcats` that are any (0 is none).
fn given(subcats: &[u32]) -> Vec<u32> {
    subcats.iter().copied().filter(|&s| s > 0).collect()
}

/// Every linked system of `cfg`, trunked and conventional.
fn linked(cfg: &Config) -> Vec<Linked> {
    let trunked = cfg.systems.iter().filter_map(|s| s.radio_reference.as_ref().filter(|l| l.sid > 0).map(|l| Linked { id: s.id, link: Link::System(l.sid), keep_updated: l.keep_updated }));
    let conventional = cfg.conventional.iter().filter_map(|v| {
        let l = v.radio_reference.as_ref()?;
        let subcats = given(&l.subcats);
        (!subcats.is_empty()).then_some(Linked { id: v.id, link: Link::Subcats(subcats), keep_updated: l.keep_updated })
    });
    trunked.chain(conventional).collect()
}

/// What each linked system last took, kept in the store ([`Kind::RadioReference`]: one document, by
/// system id), and the systems whose daily update keeps failing (this run's).
#[derive(Default)]
pub struct Updates(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    last: BTreeMap<SystemId, Updated>,
    failing: BTreeMap<SystemId, Failing>,
}

/// A system's daily update, failing: its waits, when it's tried again (Unix s), and why it failed.
struct Failing {
    link: Link,
    asks: Every,
    next: u64,
    error: String,
}

impl Updates {
    /// As earlier runs kept them, of the systems `cfg` still has.
    pub fn load(db: &Db, cfg: &Config) -> Updates {
        let last = crate::kept::read(db, Kind::RadioReference, "").and_then(|t| serde_json::from_str(&t).inspect_err(|e| log::warn!("Store: what RadioReference last gave not read ({e})")).ok()).unwrap_or_default();
        let u = Updates(Mutex::new(Kept { last, failing: BTreeMap::new() }));
        u.forget_removed(db, cfg);
        u
    }

    fn keep(k: &Kept, db: &Db) {
        crate::kept::write(db, Kind::RadioReference, "", serde_json::to_string(&k.last).unwrap_or_default());
    }

    /// A system no longer in `cfg` takes what's kept of it along.
    pub fn forget_removed(&self, db: &Db, cfg: &Config) {
        let mut k = self.0.lock().unwrap();
        let (had, here) = (k.last.len(), |id: &SystemId| cfg.system_ids().any(|(i, _)| i == *id));
        k.last.retain(|id, _| here(id));
        k.failing.retain(|id, _| here(id));
        if k.last.len() < had {
            Updates::keep(&k, db);
        }
    }

    /// System `id`'s try of `link` at `now` went as `got` says. A failure is kept beside what was last
    /// taken, not in its place; of something it isn't linked to, it's only the asker's to hear.
    fn tried(&self, db: &Db, cfg: &Config, id: SystemId, link: &Link, got: &Result<Updated, String>, now: u64) {
        let mut k = self.0.lock().unwrap();
        let u = match got {
            Ok(u) => {
                k.failing.remove(&id);
                Updated { at: now, succeeded_at: now, error: None, ..u.clone() }
            }
            Err(e) => {
                if !linked(cfg).iter().any(|l| l.id == id && l.link == *link) {
                    return;
                }
                let before = k.last.remove(&id).filter(|u| link.is_of(u)).unwrap_or_else(|| link.updated());
                Updated { at: now, error: Some(e.clone()), ..before }
            }
        };
        k.last.insert(id, u);
        Updates::keep(&k, db);
    }

    /// System `id`'s daily update of `link` failed at `now`: tried again sooner than the next day's.
    fn failed(&self, id: SystemId, link: &Link, error: String, now: u64) {
        let mut k = self.0.lock().unwrap();
        let mut asks = k.failing.remove(&id).filter(|f| f.link == *link).map_or(UPDATES, |f| f.asks);
        let next = now + asks.asked(false).as_secs();
        k.failing.insert(id, Failing { link: link.clone(), asks, next, error });
    }

    /// Whether `l` is to be taken again at `now`: when its failures say, else a day after it was last taken.
    fn due(&self, l: &Linked, now: u64) -> bool {
        let k = self.0.lock().unwrap();
        match k.failing.get(&l.id).filter(|f| f.link == l.link) {
            Some(f) => now >= f.next,
            None => k.last.get(&l.id).filter(|u| l.link.is_of(u) && u.succeeded_at > 0).is_none_or(|u| now >= u.succeeded_at + UPDATES.every.as_secs()),
        }
    }

    /// The systems of `cfg` kept updated whose updates keep failing ([`trunk_app::problems::update`]).
    pub fn problems(&self, cfg: &Config) -> Vec<Problem> {
        let k = self.0.lock().unwrap();
        let failing = |l: &Linked| k.failing.get(&l.id).filter(|f| l.keep_updated && f.link == l.link);
        linked(cfg).iter().filter_map(|l| failing(l).and_then(|f| trunk_app::problems::update(l.id, Service::RadioReference, f.asks.failures(), &f.error))).collect()
    }
}

/// RadioReference as an interface is told it ([`Status`]): no request is made.
pub fn status(ctx: &Ctx) -> ToClient {
    let cfg = ctx.config.lock().unwrap().clone();
    let updates = {
        let k = ctx.radioreference.0.lock().unwrap();
        linked(&cfg).iter().filter_map(|l| k.last.get(&l.id).filter(|u| l.link.is_of(u)).map(|u| (l.id, u.clone()))).collect()
    };
    let account = login().map(|l| Account { username: l.username, premium_until: l.premium_until });
    ToClient::RadioReference(Status { account, app_key: has_app_key(), updates })
}

const SIGN_IN_FIRST: &str = "Sign in to RadioReference first (Setup → RadioReference).";

/// Sign in: the login checked with RadioReference, then kept, and every interface told.
pub fn sign_in(ctx: &Ctx, username: &str, password: &str, app_key: &str) -> Result<(), String> {
    let mut l = Login { username: username.trim().into(), password: password.into(), app_key: app_key.trim().into(), premium_until: String::new() };
    if l.username.is_empty() || l.password.is_empty() {
        return Err("A RadioReference username and password, please.".into());
    }
    if has_app_key() {
        l.app_key.clear();
    }
    let a = account(&l)?;
    l.premium_until = a.premium_until;
    keep_login(&l)?;
    // (What failed for the login is tried again now.)
    ctx.radioreference.0.lock().unwrap().failing.values_mut().for_each(|f| f.next = 0);
    publish(&ctx.hub, status(ctx));
    Ok(())
}

/// Sign out: the login is forgotten (links and the talkgroups taken stay).
pub fn sign_out(ctx: &Ctx) -> Result<(), String> {
    forget_login()?;
    *SHOWN.lock().unwrap() = None;
    ctx.radioreference.0.lock().unwrap().failing.clear();
    publish(&ctx.hub, status(ctx));
    Ok(())
}

/// The RadioReference systems with System ID `sys_id`.
pub fn find(sys_id: u16) -> Result<Vec<Found>, String> {
    systems_with_sysid(&login().ok_or(SIGN_IN_FIRST)?, sys_id)
}

/// Where what system `sid` gives came from, now.
fn origin(sid: u32) -> Origin {
    Origin { kind: OriginKind::RadioReference, name: format!("RadioReference system {sid}"), at: crate::clock::unix_s() as i64 }
}

/// What each site being decoded says of itself (none: not recording, or another's control channel).
fn heard(ctx: &Ctx) -> BTreeMap<SiteId, SiteIdentity> {
    let status = crate::iq_capture::live(ctx).map(|l| l.status);
    status.into_iter().flat_map(|s| s.sites).filter(|s| s.mismatch.is_none()).map(|s| (s.site_id, s.identity.to_site())).collect()
}

/// `rr`'s talkgroups as rows to merge, and where they're from. Err: it has none (an empty
/// answer isn't taken as every talkgroup gone).
fn rows_of(rr: &RrSystem) -> Result<(Vec<TalkgroupRow>, Origin), String> {
    if rr.talkgroups.is_empty() {
        return Err(format!("RadioReference lists no talkgroups for system {}.", rr.sid));
    }
    Ok((rr.talkgroups.iter().cloned().map(|tg| TalkgroupRow { tg, ..TalkgroupRow::default() }).collect(), origin(rr.sid)))
}

/// Err: `cfg` has no trunked system `id`.
fn trunked(cfg: &Config, id: SystemId) -> Result<(), String> {
    cfg.systems.iter().any(|s| s.id == id).then_some(()).ok_or_else(|| "Only a trunked system has a RadioReference system.".into())
}

/// What [`update`] would do to system `id` from RadioReference system `sid`: asked of
/// RadioReference now, nothing linked or kept.
pub fn preview(ctx: &Ctx, id: SystemId, sid: u32) -> Result<Preview, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    trunked(&ctx.config.lock().unwrap(), id)?;
    let rr = system(&login, sid)?;
    let p = preview_of(ctx, id, &rr)?;
    *SHOWN.lock().unwrap() = Some(Shown { at: Instant::now(), rr });
    Ok(p)
}

/// [`preview`], of what RadioReference gave (`rr`).
fn preview_of(ctx: &Ctx, id: SystemId, rr: &RrSystem) -> Result<Preview, String> {
    let (rows, from) = rows_of(rr)?;
    let (talkgroups, changes) = crate::runtime::preview_talkgroups(ctx, id, rows, from);
    let mut cfg = ctx.config.lock().unwrap().clone();
    trunked(&cfg, id)?;
    let sites = cfg.name_sites(id, &heard(ctx), &rr.sites, &origin(rr.sid));
    Ok(Preview { sid: rr.sid, name: rr.name.clone(), city: rr.city.clone(), merged: trunk_core::trunk::Merged::of(&changes), changes, talkgroups, sites })
}

/// Link system `id` to `link` and take what it has now: a trunked system's talkgroups (merged:
/// [`crate::runtime::merge_talkgroups`]) and sites' names ([`trunk_app::Config::name_sites`]), a conventional
/// system's channels ([`merge_channels`]). How it went is kept either way ([`Updates`]), and every interface told.
pub fn update(ctx: &Ctx, id: SystemId, link: &Link) -> Result<Updated, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    let taken = match link {
        Link::System(sid) => {
            trunked(&ctx.config.lock().unwrap(), id)?;
            // (What a preview just showed, once: the next asks again.)
            let shown = SHOWN.lock().unwrap().take_if(|s| s.rr.sid == *sid).and_then(|s| s.of(*sid));
            shown.map_or_else(|| system(&login, *sid), Ok).and_then(|rr| take(ctx, id, &rr))
        }
        Link::Subcats(subcats) => take_channels(ctx, id, subcats, &|scid| subcat_channels(&login, scid)),
    };
    let cfg = ctx.config.lock().unwrap().clone();
    ctx.radioreference.tried(&ctx.db, &cfg, id, link, &taken, crate::clock::unix_s() as u64);
    publish(&ctx.hub, status(ctx));
    let name = crate::runtime::short_name(ctx, id);
    match &taken {
        Ok(Updated { merged: m, .. }) => log::info!("{name}: taken from RadioReference: {} added, {} updated, {} of yours kept, {} removed", m.added, m.updated, m.kept, m.removed),
        Err(e) => log::warn!("{name}: not updated from RadioReference: {e}"),
    }
    taken
}

/// [`update`], of what RadioReference gave (`rr`): the config first (the link, the sites' names), then the talkgroups.
/// Err: the edit was refused, and nothing is changed.
fn take(ctx: &Ctx, id: SystemId, rr: &RrSystem) -> Result<Updated, String> {
    let (rows, from) = rows_of(rr)?;
    let (sid, heard) = (rr.sid, heard(ctx));
    let mut sites_named = 0;
    crate::server::edit_config(ctx, |c| {
        if let Some(s) = c.systems.iter_mut().find(|s| s.id == id) {
            let keep_updated = s.radio_reference.as_ref().is_some_and(|l| l.sid == sid && l.keep_updated);
            s.radio_reference = Some(RadioReferenceLink { sid, keep_updated });
        }
        sites_named = c.name_sites(id, &heard, &rr.sites, &from).len();
    })?;
    Ok(Updated { sid, merged: crate::runtime::merge_talkgroups(ctx, id, rows, from), sites_named, ..Default::default() })
}

/// Each system kept updated that's due ([`Updates::due`]), updated (signed in only). Every minute.
pub fn keep_updated(ctx: &Ctx) {
    let now = || crate::clock::unix_s() as u64;
    let cfg = ctx.config.lock().unwrap().clone();
    let due: Vec<Linked> = linked(&cfg).into_iter().filter(|l| l.keep_updated && ctx.radioreference.due(l, now())).collect();
    if due.is_empty() || login().is_none() {
        return;
    }
    for l in due {
        if let Err(e) = update(ctx, l.id, &l.link) {
            ctx.radioreference.failed(l.id, &l.link, e, now());
        }
    }
}

/// [`update`], of a conventional system: linked to RadioReference subcategories `subcats`, the channels
/// `channels` has of each added. Not while its channels are a linked channel file's (that file is theirs).
fn take_channels(ctx: &Ctx, id: SystemId, subcats: &[u32], channels: &dyn Fn(u32) -> Result<(Vec<Channel>, usize), String>) -> Result<Updated, String> {
    let file = {
        let cfg = ctx.config.lock().unwrap();
        let v = cfg.conventional.iter().find(|v| v.id == id).ok_or("Only a conventional system has RadioReference subcategories.")?;
        !v.channel_file.trim().is_empty()
    };
    if file {
        return Err("Its channels are a channel file's: unlink the file to take RadioReference's here.".to_string());
    }
    let subcats = given(subcats);
    if subcats.is_empty() {
        return Err("Which RadioReference subcategory? Its number, or its page's address.".into());
    }
    let mut new = Vec::new();
    let mut skipped = 0;
    for &scid in &subcats {
        let (rows, s) = channels(scid)?;
        new.extend(rows);
        skipped += s;
    }
    if new.is_empty() {
        return Err(format!("RadioReference lists no channels this recorder records there{}.", if skipped > 0 { format!(" ({skipped} in other modes)") } else { String::new() }));
    }
    let mut merged = trunk_core::trunk::Merged::default();
    crate::server::edit_config(ctx, |c| {
        let elsewhere: Vec<Channel> = c.conventional.iter().filter(|v| v.id != id).flat_map(|v| v.channels.clone()).collect();
        if let Some(v) = c.conventional.iter_mut().find(|v| v.id == id) {
            merged = merge_channels(&mut v.channels, new, &elsewhere);
            let keep_updated = v.radio_reference.as_ref().is_some_and(|l| l.keep_updated);
            v.radio_reference = Some(RadioReferenceChannels { subcats: subcats.clone(), keep_updated });
        }
    })?;
    Ok(Updated { subcats, merged, ..Default::default() })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The request for operation `op` with `args` (name, XSD type, value) and `login`'s authInfo.
fn envelope(op: &str, args: &[(&str, &str, String)], login: &Login) -> String {
    let mut body = String::new();
    for (name, ty, v) in args {
        body.push_str(&format!("<{name} xsi:type=\"xsd:{ty}\">{}</{name}>", xml_escape(v)));
    }
    let auth = [("username", login.username.as_str()), ("password", login.password.as_str()), ("appKey", login.app_key()), ("version", "latest"), ("style", "rpc")];
    body.push_str("<authInfo xsi:type=\"ns1:authInfo\">");
    for (name, v) in auth {
        body.push_str(&format!("<{name} xsi:type=\"xsd:string\">{}</{name}>", xml_escape(v)));
    }
    body.push_str("</authInfo>");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><SOAP-ENV:Envelope xmlns:SOAP-ENV=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:ns1=\"{NS}\" xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmlns:SOAP-ENC=\"http://schemas.xmlsoap.org/soap/encoding/\" SOAP-ENV:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><SOAP-ENV:Body><ns1:{op}>{body}</ns1:{op}></SOAP-ENV:Body></SOAP-ENV:Envelope>"
    )
}

/// Ask RadioReference: its answer's text, or why there's none (for the user).
fn call(login: &Login, op: &str, args: &[(&str, &str, String)]) -> Result<String, String> {
    if login.app_key().is_empty() {
        return Err("This build has no RadioReference app key: sign in again with one.".into());
    }
    let r = http::agent(Duration::from_secs(60))
        .post(ENDPOINT)
        .header("Content-Type", "text/xml; charset=utf-8")
        .header("SOAPAction", format!("\"{NS}#{op}\""))
        .send(envelope(op, args, login));
    let a = http::Answer::read("RadioReference", 32 << 20, r)?;
    let text = decode(&a.body);
    if a.status != 200 {
        // (A fault is an HTTP 500 with its reason in the body.)
        return Err(Document::parse(&text).ok().and_then(|d| fault(&d)).unwrap_or_else(|| a.refused("RadioReference didn't answer")));
    }
    Ok(text)
}

/// An answer's text: RadioReference's are ISO-8859-1, each byte a character.
fn decode(body: &[u8]) -> String {
    let head = String::from_utf8_lossy(&body[..body.len().min(100)]).to_ascii_lowercase();
    if head.contains("iso-8859-1") {
        body.iter().map(|&b| b as char).collect()
    } else {
        String::from_utf8_lossy(body).into_owned()
    }
}

/// A fault's reason, for the user.
fn fault(d: &Document) -> Option<String> {
    let f = d.descendants().find(|n| n.has_tag_name_local("Fault"))?;
    let (code, why) = (text(f, "faultcode"), text(f, "faultstring"));
    Some(match code.as_str() {
        "AUTH" => format!("RadioReference didn't take the login: {why}"),
        _ => format!("RadioReference: {why}"),
    })
}

trait Local {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl Local for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

/// The answer's `return`, or the fault's reason.
fn answer<'a>(d: &'a Document<'a>) -> Result<Node<'a, 'a>, String> {
    if let Some(f) = fault(d) {
        return Err(f);
    }
    d.descendants().find(|n| n.has_tag_name_local("return")).ok_or_else(|| "RadioReference's answer had nothing in it.".to_string())
}

fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|e| format!("RadioReference's answer didn't read ({e})."))
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.has_tag_name_local(name))
}

/// Child `name`'s text, trimmed ("": none).
fn text(n: Node, name: &str) -> String {
    n.children().find(|c| c.has_tag_name_local(name)).and_then(|c| c.text()).unwrap_or("").trim().to_string()
}

fn number<T: std::str::FromStr>(n: Node, name: &str) -> Option<T> {
    text(n, name).parse().ok()
}

/// An array's items.
fn items<'a>(n: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    n.children().filter(|c| c.is_element())
}

fn parse_account(text_: &str) -> Result<Account, String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    Ok(Account { username: text(r, "username"), premium_until: text(r, "subExpireDate") })
}

fn parse_found(text_: &str) -> Result<Vec<Found>, String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    Ok(items(r)
        .filter_map(|i| Some(Found { sid: number(i, "sid")?, name: text(i, "sName"), city: text(i, "sCity"), updated: text(i, "lastUpdated") }))
        .collect())
}

/// A system's details: its name, city and System IDs, and its type and flavor (numbers).
fn parse_details(text_: &str) -> Result<(RrSystem, u32, u32), String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    let hex = |n: Node, f: &str| u32::from_str_radix(text(n, f).trim().trim_start_matches("0x"), 16).ok();
    let sys_ids = child(r, "sysid").map(|x| items(x).filter_map(|i| Some(RrSysId { sys_id: hex(i, "sysid").filter(|&s| s > 0)?, wacn: hex(i, "wacn").filter(|&w| w > 0) })).collect()).unwrap_or_default();
    let sys = RrSystem { name: text(r, "sName"), city: text(r, "sCity"), sys_ids, ..Default::default() };
    Ok((sys, number(r, "sType").unwrap_or(0), number(r, "sFlavor").unwrap_or(0)))
}

/// Field `field` of the item in a type, flavor or voice list (`getTrsType`…) that is type
/// `s_type` (and flavor `s_flavor`, where the item has one); else of its only item.
fn described(text_: &str, s_type: u32, s_flavor: u32, field: &str) -> String {
    let Ok(d) = parse(text_) else { return String::new() };
    let Ok(r) = answer(&d) else { return String::new() };
    let list: Vec<Node> = items(r).collect();
    let is = |i: &Node| number::<u32>(*i, "sType") == Some(s_type) && number::<u32>(*i, "sFlavor").is_none_or(|f| f == s_flavor);
    list.iter().find(|i| is(i)).or(if list.len() == 1 { list.first() } else { None }).map(|i| text(*i, field).trim().to_string()).unwrap_or_default()
}

/// A system's sites: their numbers, name, NAC, where they are, and their frequencies, each with
/// its LCN and whether it's a control channel (`use` "c"; an alternate one "a").
fn parse_sites(text_: &str) -> Result<Vec<RrSite>, String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    let place = |n: Node, f: &str| number::<f64>(n, f).filter(|x| *x != 0.0 && x.is_finite());
    Ok(items(r)
        .map(|s| RrSite {
            rfss: number(s, "rfss"),
            site: number(s, "siteNumber"),
            nac: u16::from_str_radix(text(s, "nac").trim(), 16).ok().filter(|&n| n > 0),
            name: text(s, "siteDescr"),
            lat: place(s, "lat"),
            lon: place(s, "lon"),
            freqs: child(s, "siteFreqs")
                .map(|f| {
                    items(f)
                        .filter_map(|x| {
                            let mhz = number::<f64>(x, "freq").filter(|mhz| *mhz > 0.0)?;
                            let used = text(x, "use").trim().to_lowercase();
                            Some(RrFreq { hz: (mhz * 1e6).round() as u64, lcn: number(x, "lcn").filter(|&l| l > 0), control: used.starts_with('c') || used.starts_with('a'), color_code: number(x, "colorCode") })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            rebanded: number::<u32>(s, "rebanded").unwrap_or(0) != 0,
            splinter: number::<u32>(s, "splinter").unwrap_or(0) != 0,
        })
        .collect())
}

fn parse_categories(text_: &str) -> Result<HashMap<u32, String>, String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    Ok(items(r).filter_map(|c| Some((number(c, "tgCid")?, text(c, "tgCname")))).collect())
}

/// RadioReference's talkgroups as a talkgroup list's rows: the mode with its
/// encryption ([`mode`]), alpha tag, description, its first tag, and its
/// category (`cats`: by id) as the group. In RadioReference's order.
fn parse_talkgroups(text_: &str, cats: &HashMap<u32, String>) -> Result<Vec<TalkgroupRow>, String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    let mut seen = std::collections::HashSet::new();
    Ok(items(r)
        .filter_map(|t| {
            let number = tg_number(t)?;
            seen.insert(number).then_some(())?;
            let tag = child(t, "tags").and_then(|x| items(x).map(|i| text(i, "tagDescr")).find(|s| !s.is_empty())).unwrap_or_default();
            let group = number_of(t, "tgCid").and_then(|c| cats.get(&c).cloned()).unwrap_or_default();
            let tg = Talkgroup { number, mode: mode(&text(t, "tgMode"), number_of(t, "enc").unwrap_or(0)), alpha_tag: text(t, "tgAlpha"), description: text(t, "tgDescr"), tag, group, priority: 1, ..Talkgroup::default() };
            Some(TalkgroupRow { tg, ..TalkgroupRow::default() })
        })
        .collect())
}

fn number_of(n: Node, name: &str) -> Option<u32> {
    number(n, name)
}

/// A talkgroup's number as this recorder numbers its kind's: `tgDec` (P25, SmartNet, DMR, NXDN,
/// TETRA, and EDACS's and LTR's when RadioReference gives a number), else the label it's written
/// as, in `tgDec` or `tgSubfleet` ([`label_number`]).
fn tg_number(t: Node) -> Option<u32> {
    number_of(t, "tgDec").filter(|&n| n > 0).or_else(|| label_number(&text(t, "tgDec"))).or_else(|| label_number(&text(t, "tgSubfleet")))
}

/// A talkgroup written as RadioReference writes LTR's (`A-HH-GGG`: `1-05-123` → 105123, as the
/// LTR decoder numbers them) or EDACS's AFS (`AA-FFS`: `03-091` → 457, its 4:4:3 bits).
fn label_number(label: &str) -> Option<u32> {
    let parts: Vec<u32> = label.trim().split('-').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    match parts[..] {
        [a, h, g] if a <= 1 && h <= 99 && g <= 255 => Some(trunk_core::ltr::ltr_talkgroup(a == 1, h as u8, g as u8)),
        [a, fs] if a <= 15 && fs <= 157 && fs % 10 <= 7 => Some((a << 7) | ((fs / 10) << 3) | (fs % 10)),
        _ => None,
    }
}

/// RadioReference subcategory `scid`'s frequencies as channel rows ([`channel_rows`]).
pub fn subcat_channels(login: &Login, scid: u32) -> Result<(Vec<Channel>, usize), String> {
    channel_rows(&call(login, "getSubcatFreqs", &[("scid", "int", scid.to_string())])?)
}

/// A subcategory's frequencies as a conventional system's channels: written as a channel file
/// and read as one ([`trunk_app::channels::parse`]), so RadioReference's codes (`151.4 PL`, `023
/// DPL`, NACs, colour codes and slots, RANs) read as a pasted table's. Modes this recorder
/// doesn't record (D-Star, Fusion, telemetry …) are left out: how many.
fn channel_rows(text_: &str) -> Result<(Vec<Channel>, usize), String> {
    let d = parse(text_)?;
    let r = answer(&d)?;
    let cell = |v: &str| if v.contains([',', '"']) { format!("\"{}\"", v.replace('"', "\"\"")) } else { v.to_string() };
    let mut csv = String::from("Frequency,Mode,Alpha Tag,Description,Tag,Code\n");
    let (mut rows, mut skipped) = (0, 0);
    for f in items(r) {
        let Some(mhz) = number::<f64>(f, "out").filter(|m| *m > 0.0) else { continue };
        let Some(mode) = channel_mode(&text(f, "mode")) else {
            skipped += 1;
            continue;
        };
        let tone = text(f, "tone");
        let code = match mode {
            "dmr" => {
                let (cc, slot, tg) = (text(f, "colorCode"), text(f, "slot"), text(f, "tg"));
                let mut c = if cc.is_empty() { tone.clone() } else { format!("CC{cc}") };
                if !slot.is_empty() {
                    c.push_str(&format!(" TS{slot}"));
                }
                if !tg.is_empty() {
                    c.push_str(&format!(" TG{tg}"));
                }
                c.trim().to_string()
            }
            // (Carrier squelch: any.)
            _ if tone.eq_ignore_ascii_case("csq") => String::new(),
            _ => tone,
        };
        let tag = child(f, "tags").and_then(|x| items(x).map(|i| text(i, "tagDescr")).find(|s| !s.is_empty())).unwrap_or_default();
        csv.push_str(&[format!("{mhz}"), mode.into(), text(f, "alpha"), text(f, "descr"), tag, code].iter().map(|v| cell(v)).collect::<Vec<_>>().join(","));
        csv.push('\n');
        rows += 1;
    }
    if rows == 0 {
        return Ok((vec![], skipped));
    }
    Ok((trunk_app::channels::parse(&csv)?.channels, skipped))
}

/// A channel file's mode for RadioReference's (none: one this recorder doesn't record).
fn channel_mode(rr: &str) -> Option<&'static str> {
    let m = rr.trim().to_ascii_uppercase();
    Some(match m.as_str() {
        "FM" | "FMN" | "NFM" | "FMW" | "" => "fm",
        "AM" => "am",
        _ if m.starts_with("P25") || m == "APCO" => "p25",
        _ if m.starts_with("DMR") || m.starts_with("MOTOTRBO") => "dmr",
        _ if m.starts_with("NXDN") || m.starts_with("IDAS") || m.starts_with("NEXEDGE") => "nxdn",
        _ => return None,
    })
}

/// `new` channels taken into `old`: one `old` has already (its frequency, code, slot and
/// talkgroup matched) stays as it is, whatever RadioReference names it, and so does one on a
/// frequency another system has (`elsewhere`: one moved there); the others are added at the end. What it did (none renamed or dropped).
pub fn merge_channels(old: &mut Vec<Channel>, new: Vec<Channel>, elsewhere: &[Channel]) -> trunk_core::trunk::Merged {
    let key = |c: &Channel| ((c.freq_hz / 10.0).round() as i64, c.code.to_ascii_lowercase(), c.slot, c.match_talkgroup);
    let mut m = trunk_core::trunk::Merged::default();
    for c in new {
        match old.iter().find(|o| key(o) == key(&c)) {
            Some(o) if o.name != c.name || o.description != c.description => m.kept += 1,
            Some(_) => {}
            None if elsewhere.iter().any(|o| o.shares(&c)) => m.kept += 1,
            None => {
                old.push(c);
                m.added += 1;
            }
        }
    }
    m
}

/// A talkgroup's mode as a talkgroup list writes it ([`trunk_core::trunk::radioreference_mode`],
/// which reads a pasted table's too): none given is digital; one it doesn't know stays as it is,
/// unless it's all encrypted.
fn mode(rr: &str, enc: u32) -> String {
    let m = if rr.trim().is_empty() { "D" } else { rr.trim() };
    trunk_core::trunk::radioreference_mode(m, enc).unwrap_or_else(|| if enc >= 2 { "E" } else { m }.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trunk_app::config::System;

    /// An answer as RadioReference sends it (NuSOAP, rpc/encoded), around `ret`.
    fn soap(op: &str, ret: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="ISO-8859-1"?><SOAP-ENV:Envelope SOAP-ENV:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/" xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:SOAP-ENC="http://schemas.xmlsoap.org/soap/encoding/" xmlns:tns="http://api.radioreference.com/soap2"><SOAP-ENV:Body><ns1:{op}Response xmlns:ns1="http://api.radioreference.com/soap2">{ret}</ns1:{op}Response></SOAP-ENV:Body></SOAP-ENV:Envelope>"#
        )
    }

    #[test]
    fn a_request_carries_the_login_escaped() {
        let l = Login { username: "luke".into(), password: "a<b&c".into(), app_key: "k".into(), ..Default::default() };
        let e = envelope("getTrsSites", &[("sid", "int", "6999".into())], &l);
        assert!(e.contains(r#"<ns1:getTrsSites><sid xsi:type="xsd:int">6999</sid><authInfo xsi:type="ns1:authInfo"><username xsi:type="xsd:string">luke</username><password xsi:type="xsd:string">a&lt;b&amp;c</password>"#), "{e}");
        assert!(e.contains("<version xsi:type=\"xsd:string\">latest</version><style xsi:type=\"xsd:string\">rpc</style>"));
        assert!(Document::parse(&e).is_ok());
    }

    /// The fault RadioReference really sends (asked with no login, 2026-12-22).
    #[test]
    fn a_fault_says_why() {
        let f = r#"<?xml version="1.0" encoding="ISO-8859-1"?><SOAP-ENV:Envelope SOAP-ENV:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"
  xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/"
  xmlns:xsd="http://www.w3.org/2001/XMLSchema"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
  xmlns:SOAP-ENC="http://schemas.xmlsoap.org/soap/encoding/">
<SOAP-ENV:Body><SOAP-ENV:Fault><faultcode xsi:type="xsd:string">AUTH</faultcode><faultstring xsi:type="xsd:string">No username or password entered</faultstring><faultactor xsi:type="xsd:string"></faultactor><detail xsi:type="xsd:string"></detail></SOAP-ENV:Fault></SOAP-ENV:Body></SOAP-ENV:Envelope>"#;
        assert_eq!(parse_account(f), Err("RadioReference didn't take the login: No username or password entered".into()));
    }

    #[test]
    fn its_text_is_latin_1() {
        let body = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>Pe\xf1a</a>";
        assert!(decode(body).ends_with("<a>Peña</a>"));
        assert_eq!(decode("<?xml version=\"1.0\"?><a>Peña</a>".as_bytes()), "<?xml version=\"1.0\"?><a>Peña</a>");
    }

    #[test]
    fn an_account_systems_and_sites() {
        let a = soap("getUserData", r#"<return xsi:type="tns:UserInfo"><username xsi:type="xsd:string">luke</username><subExpireDate xsi:type="xsd:string">12-31-2027</subExpireDate></return>"#);
        assert_eq!(parse_account(&a).unwrap(), Account { username: "luke".into(), premium_until: "12-31-2027".into() });
        let f = soap("getTrsBySysid", r#"<return xsi:type="SOAP-ENC:Array" SOAP-ENC:arrayType="tns:TrsListDef[2]"><item xsi:type="tns:TrsListDef"><sid xsi:type="xsd:int">6999</sid><sName xsi:type="xsd:string">DC Fire and EMS</sName><sType xsi:type="xsd:int">8</sType><sCity xsi:type="xsd:string">Washington</sCity><lastUpdated xsi:type="xsd:dateTime">2026-11-02T10:00:00</lastUpdated></item><item xsi:type="tns:TrsListDef"><sid xsi:type="xsd:int">7000</sid><sName xsi:type="xsd:string">Other</sName></item></return>"#);
        let found = parse_found(&f).unwrap();
        assert_eq!(found[0], Found { sid: 6999, name: "DC Fire and EMS".into(), city: "Washington".into(), updated: "2026-11-02T10:00:00".into() });
        assert_eq!(found[1].city, "");
        let s = soap("getTrsSites", r#"<return xsi:type="SOAP-ENC:Array"><item xsi:type="tns:TrsSite"><siteId xsi:type="xsd:int">1</siteId><siteNumber xsi:type="xsd:int">7</siteNumber><siteDescr xsi:type="xsd:string">North Simulcast</siteDescr><rfss xsi:type="xsd:int">1</rfss><siteFreqs xsi:type="SOAP-ENC:Array"><item xsi:type="tns:TrsSiteFreq"><lcn xsi:type="xsd:int">0</lcn><freq xsi:type="xsd:decimal">857.9875</freq><use xsi:type="xsd:string">d</use></item><item xsi:type="tns:TrsSiteFreq"><freq xsi:type="xsd:decimal">858.2125</freq><use xsi:type="xsd:string"></use></item></siteFreqs></item></return>"#);
        let sites = parse_sites(&s).unwrap();
        let freq = |hz, lcn, control| RrFreq { hz, lcn, control, color_code: None };
        assert_eq!(sites, [RrSite { rfss: Some(1), site: Some(7), name: "North Simulcast".into(), freqs: vec![freq(857_987_500, None, false), freq(858_212_500, None, false)], ..Default::default() }]);
    }

    #[test]
    fn talkgroups_as_a_lists_rows() {
        let cats = parse_categories(&soap("getTrsTalkgroupCats", r#"<return xsi:type="SOAP-ENC:Array"><item xsi:type="tns:TalkgroupCat"><tgCid xsi:type="xsd:int">42</tgCid><tgCname xsi:type="xsd:string">Fire Dispatch</tgCname></item></return>"#)).unwrap();
        let t = soap(
            "getTrsTalkgroups",
            r#"<return xsi:type="SOAP-ENC:Array"><item xsi:type="tns:Talkgroup"><tgId xsi:type="xsd:int">1</tgId><tgDec xsi:type="xsd:int">101</tgDec><tgDescr xsi:type="xsd:string">Fire Dispatch &amp; Paging</tgDescr><tgAlpha xsi:type="xsd:string">FD Disp</tgAlpha><tgMode xsi:type="xsd:string">D</tgMode><enc xsi:type="xsd:int">0</enc><tags xsi:type="SOAP-ENC:Array"><item xsi:type="tns:tag"><tagId xsi:type="xsd:int">3</tagId><tagDescr xsi:type="xsd:string">Fire Dispatch</tagDescr></item></tags><tgCid xsi:type="xsd:int">42</tgCid></item><item xsi:type="tns:Talkgroup"><tgDec xsi:type="xsd:int">102</tgDec><tgAlpha xsi:type="xsd:string">FD Tac</tgAlpha><tgMode xsi:type="xsd:string">T</tgMode><enc xsi:type="xsd:int">2</enc><tgCid xsi:type="xsd:int">9</tgCid></item><item xsi:type="tns:Talkgroup"><tgDec xsi:type="xsd:int">101</tgDec><tgAlpha xsi:type="xsd:string">Twice</tgAlpha></item></return>"#,
        );
        let rows = parse_talkgroups(&t, &cats).unwrap();
        assert_eq!(rows.len(), 2, "a number twice: the first");
        let tg = &rows[0].tg;
        assert_eq!((tg.number, tg.mode.as_str(), tg.alpha_tag.as_str(), tg.description.as_str(), tg.tag.as_str(), tg.group.as_str()), (101, "D", "FD Disp", "Fire Dispatch & Paging", "Fire Dispatch", "Fire Dispatch"));
        assert_eq!((rows[1].tg.mode.as_str(), rows[1].tg.group.as_str()), ("TE", ""), "all encrypted; a category not listed");
    }

    #[test]
    fn modes_say_their_encryption() {
        assert_eq!([mode("D", 0), mode("D", 1), mode("T", 2), mode("DE", 2), mode("", 0), mode("M", 2), mode("A", 1)], ["D", "De", "TE", "DE", "D", "E", "Ae"]);
        assert_eq!([mode("d", 0), mode("t", 1), mode("e", 0), mode("X", 0), mode("X", 2)], ["D", "Te", "E", "X", "E"]);
    }

    /// Every trunked kind's talkgroups: a number (P25, SmartNet, DMR, NXDN, TETRA), or LTR's and
    /// EDACS's labels as RadioReference writes them, numbered as their decoders number them.
    #[test]
    fn talkgroups_of_every_kind() {
        assert_eq!(label_number("1-05-123"), Some(105_123), "LTR A-HH-GGG");
        assert_eq!(label_number("0-12-007"), Some(12_007));
        assert_eq!(label_number("03-091"), Some(457), "EDACS AFS");
        assert_eq!(trunk_core::edacs::afs(457), "03-091");
        assert_eq!([label_number("03-098"), label_number("2-05-123"), label_number("x"), label_number("")], [None; 4]);
        let t = soap(
            "getTrsTalkgroups",
            r#"<return><item><tgDec xsi:type="xsd:int">0</tgDec><tgSubfleet xsi:type="xsd:string">03-091</tgSubfleet><tgAlpha>Fire</tgAlpha></item><item><tgDec>1-05-123</tgDec><tgAlpha>Yard</tgAlpha></item><item><tgDec>9011</tgDec><tgSlot>2</tgSlot><tgAlpha>DMR</tgAlpha></item></return>"#,
        );
        let rows = parse_talkgroups(&t, &HashMap::new()).unwrap();
        assert_eq!(rows.iter().map(|r| (r.tg.number, r.tg.alpha_tag.as_str())).collect::<Vec<_>>(), [(457, "Fire"), (105_123, "Yard"), (9011, "DMR")]);
    }

    /// A conventional system's channels from a subcategory: each mode it records, RadioReference's
    /// codes read as a channel file reads them.
    #[test]
    fn conventional_channels_from_a_subcategory() {
        let f = soap(
            "getSubcatFreqs",
            r#"<return><item><out>154.43</out><alpha>FD Disp</alpha><descr>Fire Dispatch, North</descr><tone>151.4 PL</tone><mode>FMN</mode></item><item><out>155.1</out><alpha>EMS</alpha><tone>CSQ</tone><mode>FM</mode></item><item><out>453.5</out><alpha>PD</alpha><tone>293 NAC</tone><mode>P25</mode></item><item><out>451.2</out><alpha>Works</alpha><colorCode>1</colorCode><slot>2</slot><tg>201</tg><mode>DMR</mode></item><item><out>152.3</out><alpha>Ham</alpha><mode>DSTAR</mode></item><item><out>0</out></item></return>"#,
        );
        let (ch, skipped) = channel_rows(&f).unwrap();
        assert_eq!(skipped, 1, "D-Star isn't recorded");
        let row = |i: usize| (ch[i].freq_hz, ch[i].mode, ch[i].name.as_str(), ch[i].code.as_str(), ch[i].slot, ch[i].match_talkgroup);
        use trunk_core::trunk::ConvMode;
        assert_eq!(ch.len(), 4);
        assert_eq!((row(0).0, row(0).1, row(0).2), (154_430_000.0, ConvMode::Fm, "FD Disp"));
        assert_eq!(ch[0].description, "Fire Dispatch, North", "a comma kept in its cell");
        assert!(!ch[0].code.is_empty(), "the tone: {:?}", ch[0].code);
        assert_eq!(ch[1].code, "", "carrier squelch: any");
        assert_eq!(ch[2].mode, ConvMode::P25);
        assert_eq!((row(3).1, row(3).4, row(3).5), (ConvMode::Dmr, Some(2), Some(201)), "colour code, slot and talkgroup");
        // Taken again: what's there stays, the new is added.
        let mut have = vec![ch[0].clone()];
        have[0].name = "Mine".into();
        let m = merge_channels(&mut have, ch.clone(), &[]);
        assert_eq!((m.added, m.kept, have.len(), have[0].name.as_str()), (3, 1, 4, "Mine"));
        assert_eq!(merge_channels(&mut have, ch.clone(), &[]), trunk_core::trunk::Merged { kept: 1, ..Default::default() });
        // One moved to another system stays there: a frequency belongs to one.
        let moved = have.split_off(3);
        let m = merge_channels(&mut have, ch, &moved);
        assert_eq!((m.added, m.kept, have.len()), (0, 2, 3));
    }

    /// A system to add: its name, city and System IDs (hex, WACN too), its kind in
    /// RadioReference's words, and its sites' NAC, place, LCNs and control channels.
    #[test]
    fn a_system_to_add() {
        let d = soap("getTrsDetails", r#"<return xsi:type="tns:Trs"><sName xsi:type="xsd:string">DC Fire and EMS</sName><sType xsi:type="xsd:int">8</sType><sFlavor xsi:type="xsd:int">2</sFlavor><sCity>Washington</sCity><sysid xsi:type="SOAP-ENC:Array"><item xsi:type="tns:trsSysidDef"><sysid xsi:type="xsd:string">445</sysid><wacn xsi:type="xsd:string">BEE00</wacn></item><item><sysid>0</sysid></item></sysid></return>"#);
        let (sys, t, f) = parse_details(&d).unwrap();
        assert_eq!((sys.name.as_str(), sys.city.as_str(), t, f), ("DC Fire and EMS", "Washington", 8, 2));
        assert_eq!(sys.sys_ids, [RrSysId { sys_id: 0x445, wacn: Some(0xBEE00) }]);
        let types = soap("getTrsType", r#"<return><item><sType>1</sType><sTypeDescr>Motorola Type II Smartzone</sTypeDescr></item><item><sType>8</sType><sTypeDescr>Project 25 Phase II</sTypeDescr></item></return>"#);
        assert_eq!(described(&types, 8, 2, "sTypeDescr"), "Project 25 Phase II");
        let flavors = soap("getTrsFlavor", r#"<return><item><sType>8</sType><sFlavor>1</sFlavor><sFlavorDescr>Phase I</sFlavorDescr></item><item><sType>8</sType><sFlavor>2</sFlavor><sFlavorDescr>Phase II</sFlavorDescr></item></return>"#);
        assert_eq!(described(&flavors, 8, 2, "sFlavorDescr"), "Phase II");
        assert_eq!(described(&flavors, 9, 2, "sFlavorDescr"), "", "none of its type");
        let s = soap("getTrsSites", r#"<return><item><siteNumber>3</siteNumber><rfss>1</rfss><nac>443</nac><siteDescr>Simulcast</siteDescr><lat>38.9</lat><lon>-77.03</lon><rebanded>1</rebanded><siteFreqs><item><lcn>1</lcn><freq>855.4625</freq><use>c</use><colorCode>1</colorCode></item><item><lcn>2</lcn><freq>857.9875</freq><use>a</use></item><item><lcn>3</lcn><freq>769.90625</freq><use></use></item></siteFreqs></item><item><siteNumber>4</siteNumber><nac>0</nac><lat>0</lat></item></return>"#);
        let sites = parse_sites(&s).unwrap();
        let a = &sites[0];
        assert_eq!((a.nac, a.lat, a.lon, a.rebanded, a.splinter), (Some(0x443), Some(38.9), Some(-77.03), true, false));
        assert_eq!(a.freqs.iter().map(|f| (f.hz, f.lcn, f.control)).collect::<Vec<_>>(), [(855_462_500, Some(1), true), (857_987_500, Some(2), true), (769_906_250, Some(3), false)]);
        assert_eq!(a.freqs[0].color_code, Some(1));
        assert_eq!((sites[1].nac, sites[1].lat, sites[1].freqs.len()), (None, None, 0), "none given");
    }

    /// A preview says what an update does, row by row, and changes nothing: then the update's
    /// merge does exactly that.
    #[test]
    fn a_preview_is_what_the_update_does_and_keeps_nothing() {
        let dir = crate::db::TestDir::new("rr-preview");
        let ctx = crate::runtime::test_ctx(&dir.join("rr-preview-cap"));
        let id = crate::runtime::system_named(&ctx, "ohmarcs").unwrap();
        let csv = |t: &str| trunk_core::trunk::parse_rows(&format!("Decimal,Alpha Tag\n{t}"));
        crate::runtime::set_names(&ctx, id, csv("101,Old Fire\n102,EMS\n103,Gone\n"), Some(Origin { kind: OriginKind::RadioReference, ..Default::default() })).unwrap();
        crate::runtime::set_talkgroup(&ctx, id, 102, trunk_app::protocol::TalkgroupEdit { alpha_tag: Some("My EMS".into()), ..Default::default() }).unwrap();
        let kept = || ctx.names.lock().unwrap()[&id].talkgroups.clone();
        let (before, cfg) = (kept(), ctx.config.lock().unwrap().clone());
        let rr = RrSystem { sid: 1, name: "MARCS".into(), talkgroups: csv("101,Fire\n102,EMS\n104,New\n").into_iter().map(|r| r.tg).collect(), ..Default::default() };
        let p = preview_of(&ctx, id, &rr).unwrap();
        assert_eq!(p.merged, trunk_core::trunk::Merged { added: 1, updated: 1, kept: 1, removed: 1 });
        assert_eq!((p.sid, p.name.as_str(), p.changes.len()), (1, "MARCS", 4));
        assert_eq!(kept(), before, "nothing kept");
        assert!(*ctx.config.lock().unwrap() == cfg, "nothing linked");
        let (rows, from) = rows_of(&rr).unwrap();
        assert_eq!(crate::runtime::merge_talkgroups(&ctx, id, rows, from), p.merged);
        let names = |rows: &[TalkgroupRow]| rows.iter().map(|r| (r.tg.clone(), r.origin.as_ref().map(|o| o.kind))).collect::<Vec<_>>();
        assert_eq!(names(&kept()), names(&p.talkgroups), "the update does what was shown");
        assert!(rows_of(&RrSystem::default()).is_err(), "none listed isn't every one gone");
        // What's shown is one system's, for a while.
        let shown = Shown { at: Instant::now(), rr };
        assert!(shown.of(1).is_some() && shown.of(2).is_none());
    }

    /// An update whose edit of the config is refused changes nothing: not the talkgroups, the link or a site's name.
    /// (Naming a site of the first system leaves the second's two of one name the first thing wrong: news, so refused.)
    /// Then, taken, it does all three.
    #[test]
    fn a_refused_update_leaves_everything_as_it_was() {
        let dir = crate::db::TestDir::new("rr-refused");
        let ctx = crate::runtime::test_ctx(&dir.join("rr-refused-cap"));
        let id = crate::runtime::system_named(&ctx, "ohmarcs").unwrap();
        let csv = |t: &str| trunk_core::trunk::parse_rows(&format!("Decimal,Alpha Tag\n{t}"));
        crate::runtime::set_names(&ctx, id, csv("101,Old Fire\n"), Some(origin(1))).unwrap();
        let site = {
            let mut c = ctx.config.lock().unwrap();
            let s = &mut c.systems[0];
            (s.sites[0].name, s.sites[0].expect) = (String::new(), SiteIdentity { rfss: Some(1), site: Some(7), ..Default::default() });
            s.sites.push(crate::config::Site { id: SiteId(90), ..Default::default() });
            let other = System { id: SystemId(id.0 + 1), short_name: "other".into(), sites: vec![Default::default(), Default::default()], ..Default::default() };
            c.systems.push(other);
            c.systems[0].sites[0].id
        };
        let rr = RrSystem { sid: 1, talkgroups: csv("101,Fire\n102,EMS\n").into_iter().map(|r| r.tg).collect(), sites: vec![RrSite { rfss: Some(1), site: Some(7), name: "Butler".into(), ..Default::default() }], ..Default::default() };
        let now = || (ctx.names.lock().unwrap()[&id].talkgroups.clone(), ctx.config.lock().unwrap().clone());
        let before = now();
        assert!(take(&ctx, id, &rr).unwrap_err().contains("Two sites of other"));
        assert!(now() == before, "as it was");
        ctx.config.lock().unwrap().systems.pop();
        let u = take(&ctx, id, &rr).unwrap();
        assert_eq!((u.merged.added, u.merged.updated, u.sites_named), (1, 1, 1));
        let sys = ctx.config.lock().unwrap().systems[0].clone();
        assert_eq!((sys.sites[0].name.as_str(), sys.sites[0].name_origin.as_ref().map(|o| o.kind), sys.radio_reference.map(|l| l.sid)), ("Butler", Some(OriginKind::RadioReference), Some(1)));
        assert_eq!(sys.sites[0].id, site);
    }

    /// Each kind RadioReference names, as the recorder's: every trunked kind it records.
    #[test]
    fn every_kind_by_radioreferences_words() {
        let k = |w: &str| kind_of(w);
        let some = |x: &str| Some(x.to_string());
        assert_eq!(k("Project 25 Phase II · Phase II"), (some("p25"), None));
        assert_eq!(k("Project 25 Phase I"), (some("p25"), None));
        assert_eq!(k("Motorola Type II Smartzone"), (some("smartnet"), None));
        assert_eq!(k("Motorola Type II Smartzone Omnilink · APCO-25 Common Air Interface"), (some("smartnet"), None), "P25 voice, SmartNet's control channel");
        assert_eq!(k("Motorola Type I"), (some("smartnet"), None));
        assert_eq!(k("DMR · Capacity Plus"), (some("dmr"), None));
        assert_eq!(k("Hytera XPT"), (some("dmr"), None));
        assert_eq!(k("NXDN · Type-D"), (some("nxdn"), some("typeD")));
        assert_eq!(k("Kenwood NEXEDGE"), (some("nxdn"), None));
        assert_eq!(k("EDACS Networked · ProVoice"), (some("edacs"), None));
        assert_eq!(k("LTR Passport"), (some("ltr"), None));
        assert_eq!(k("LTR Standard"), (some("ltr"), None));
        assert_eq!(k("TETRA"), (some("tetra"), None));
        assert_eq!([k("MPT-1327"), k("iDEN"), k("")], [(None, None), (None, None), (None, None)]);
    }

    fn cfg_linked(sid: u32) -> Config {
        let link = Some(RadioReferenceLink { sid, keep_updated: true });
        let system = |id: u32, radio_reference| trunk_app::config::System { id: SystemId(id), short_name: format!("s{id}"), radio_reference, ..Default::default() };
        let conventional = trunk_app::config::Conventional { id: SystemId(3), short_name: "c".into(), radio_reference: Some(RadioReferenceChannels { subcats: vec![7, 8], keep_updated: true }), ..Default::default() };
        Config { systems: vec![system(1, link), system(2, None)], conventional: vec![conventional], ..Default::default() }
    }

    /// Taken, it's taken again a day later. A failure is tried again in minutes, longer each time, and
    /// never passes for having been taken; once it keeps failing it's a problem, gone when it's next
    /// taken. The same of a trunked and a conventional system.
    #[test]
    fn a_failed_update_is_tried_again_soon_and_told_once_it_keeps_failing() {
        const DAY: u64 = 24 * 3600;
        let (db, cfg) = (Db::disabled(), cfg_linked(6999));
        for l in linked(&cfg) {
            let u = Updates::default();
            let (ok, no) = (Ok(Updated { merged: trunk_core::trunk::Merged { added: 5, ..Default::default() }, ..l.link.updated() }), || Err::<Updated, _>("expired".to_string()));
            assert!(u.due(&l, 1000), "never taken");
            u.tried(&db, &cfg, l.id, &l.link, &ok, 1000);
            assert!(!u.due(&l, 1000 + DAY - 1) && u.due(&l, 1000 + DAY));
            let mut t = 1000 + DAY;
            for (n, wait) in [300, 600, 1200].into_iter().enumerate() {
                assert_eq!(u.problems(&cfg), vec![], "{n} failures: not told yet");
                u.tried(&db, &cfg, l.id, &l.link, &no(), t);
                u.failed(l.id, &l.link, "expired".into(), t);
                assert!(!u.due(&l, t + wait - 1) && u.due(&l, t + wait), "failure {n}");
                t += wait;
            }
            let last = u.0.lock().unwrap().last[&l.id].clone();
            assert_eq!((last.succeeded_at, last.merged.added, last.error.as_deref()), (1000, 5, Some("expired")), "what was last taken stays known");
            let told = u.problems(&cfg);
            assert_eq!(told.len(), 1);
            assert_eq!((&told[0].about, told[0].level), (&trunk_recorder_plugin::About::System(l.id.0), trunk_recorder_plugin::Level::Info));
            assert_eq!(told[0].what, trunk_recorder_plugin::What::UpdateFailing { service: Service::RadioReference, error: "expired".into() });
            // Not kept updated any more, or linked to another: nothing of it fails.
            let mut off = cfg.clone();
            off.systems[0].radio_reference.as_mut().unwrap().keep_updated = false;
            off.conventional[0].radio_reference.as_mut().unwrap().subcats = vec![9];
            assert_eq!(u.problems(&off), vec![]);
            u.tried(&db, &cfg, l.id, &l.link, &ok, t);
            assert_eq!(u.problems(&cfg), vec![], "taken: gone");
            assert!(!u.due(&l, t + 1200) && u.due(&l, t + DAY));
        }
    }

    /// The status goes by the system's id, so a rename keeps it; deleting the system (the one way a config
    /// is applied) forgets it.
    #[test]
    fn a_renamed_system_keeps_its_status_and_a_deleted_one_is_forgotten() {
        let dir = crate::db::TestDir::new("rr-status");
        let ctx = crate::runtime::test_ctx(&dir.join("rr-status-cap"));
        let id = crate::runtime::system_named(&ctx, "ohmarcs").unwrap();
        let rr = RrSystem { sid: 1, talkgroups: trunk_core::trunk::parse_rows("Decimal,Alpha Tag\n101,Fire\n").into_iter().map(|r| r.tg).collect(), ..Default::default() };
        let got = take(&ctx, id, &rr);
        let cfg = ctx.config.lock().unwrap().clone();
        ctx.radioreference.tried(&ctx.db, &cfg, id, &Link::System(1), &got, 1000);
        let updates = || {
            let ToClient::RadioReference(s) = status(&ctx) else { unreachable!() };
            serde_json::to_value(s).unwrap()["updates"].clone()
        };
        crate::server::edit_config(&ctx, |c| c.systems[0].short_name = "renamed".into()).unwrap();
        assert_eq!(updates()[id.0.to_string()]["succeededAt"], 1000);
        crate::server::edit_config(&ctx, |c| c.systems.retain(|s| s.id != id)).unwrap();
        assert!(ctx.radioreference.0.lock().unwrap().last.is_empty(), "gone with it");
        assert_eq!(updates(), serde_json::json!({}));
    }

    /// Kept in the store by the system's id: back after a restart, whatever the system is called by then,
    /// and gone with a system that's deleted, while running or between runs.
    #[test]
    fn what_was_taken_is_the_systems_as_long_as_it_is_there() {
        for db in Db::for_each_backend("rr-updates", Duration::from_millis(10)) {
            let mut cfg = cfg_linked(6999);
            let u = Updates::load(&db, &cfg);
            for l in linked(&cfg) {
                u.tried(&db, &cfg, l.id, &l.link, &Ok(l.link.updated()), 1000);
            }
            u.tried(&db, &cfg, SystemId(1), &Link::System(5), &Err("no such system".into()), 1100);
            db.flush().unwrap();
            cfg.systems[0].short_name = "renamed".into();
            let ids = |u: &Updates| u.0.lock().unwrap().last.keys().map(|i| i.0).collect::<Vec<_>>();
            let u = Updates::load(&db, &cfg);
            assert_eq!(ids(&u), [1, 3], "{}", db.kind());
            assert_eq!(u.0.lock().unwrap().last[&SystemId(1)].sid, 6999, "a failed try of another link isn't its");
            cfg.conventional.clear();
            u.forget_removed(&db, &cfg);
            assert_eq!(ids(&u), [1]);
            db.flush().unwrap();
            assert!(!crate::kept::read(&db, Kind::RadioReference, "").unwrap().contains("\"3\""), "{}", db.kind());
            cfg.systems.remove(0);
            assert!(ids(&Updates::load(&db, &cfg)).is_empty(), "deleted between runs");
        }
    }
}
