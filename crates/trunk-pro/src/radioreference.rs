//! RadioReference's database web service (api.radioreference.com/soap2, SOAP):
//! a trunked system's talkgroups and sites, read with the user's own
//! RadioReference premium login, as RadioReference asks of every user of it
//! (#138: RadioReference agreed that what's built from it may be shared). Asked
//! only when the user does something (signs in, finds or updates a system), or
//! once a day for a system set to keep updated ([`due`]).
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
use trunk_app::config::{Channel, RadioReferenceChannels, RadioReferenceLink, System};
use trunk_app::protocol::ToClient;
use trunk_app::radioreference::{Account, Found, Preview, RrFreq, RrSite, RrSysId, RrSystem, SiteNamed, Status, Updated};
use trunk_core::trunk::{Origin, OriginKind, Talkgroup, TalkgroupRow};

use crate::runtime::{publish, Ctx};

const ENDPOINT: &str = "https://api.radioreference.com/soap2/";
const NS: &str = "http://api.radioreference.com/soap2";
/// The app key RadioReference issued Trunk Recorder Pro, given to official builds by CI.
const APP_KEY: Option<&str> = option_env!("TRP_RADIOREFERENCE_APP_KEY");
/// A system kept updated is taken again after this long (s).
pub const UPDATE_EVERY_S: u64 = 24 * 3600;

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
    match std::fs::remove_file(login_path()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't forget the RadioReference login: {e}")),
        _ => Ok(()),
    }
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

fn updates_path() -> PathBuf {
    crate::paths::data_dir().join("radioreference-updates.json")
}

/// Each linked system's last update, by its id (read from the data folder once).
static UPDATES: Mutex<Option<BTreeMap<u32, Updated>>> = Mutex::new(None);

fn with_updates<T>(f: impl FnOnce(&mut BTreeMap<u32, Updated>) -> T) -> T {
    let mut g = UPDATES.lock().unwrap();
    let m = g.get_or_insert_with(|| std::fs::read_to_string(updates_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
    f(m)
}

/// System `system`'s update `u`, kept.
fn record(system: trunk_core::trunk::SystemId, u: Updated) {
    with_updates(|m| {
        m.insert(system.0, u);
        if let Err(p) = trunk_app::files::write(&updates_path(), serde_json::to_string(m).unwrap_or_default()) {
            log::warn!("Couldn't keep when RadioReference was last asked. {p}");
        }
    });
}

/// RadioReference as an interface is told it ([`Status`]): no request is made.
pub fn status(ctx: &Ctx) -> ToClient {
    let cfg = ctx.config.lock().unwrap().clone();
    let updates = with_updates(|m| {
        let trunked = cfg.systems.iter().filter_map(|s| {
            let link = s.radio_reference.as_ref()?;
            m.get(&s.id.0).filter(|u| u.sid == link.sid).map(|u| (s.short_name.clone(), u.clone()))
        });
        let conventional = cfg.conventional.iter().filter_map(|v| {
            v.radio_reference.as_ref()?;
            m.get(&v.id.0).filter(|u| u.sid == 0).map(|u| (v.short_name.clone(), u.clone()))
        });
        trunked.chain(conventional).collect()
    });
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
    publish(&ctx.hub, status(ctx));
    Ok(())
}

/// Sign out: the login is forgotten (links and the talkgroups taken stay).
pub fn sign_out(ctx: &Ctx) -> Result<(), String> {
    forget_login()?;
    *SHOWN.lock().unwrap() = None;
    publish(&ctx.hub, status(ctx));
    Ok(())
}

/// The RadioReference systems with System ID `sys_id`.
pub fn find(sys_id: u16) -> Result<Vec<Found>, String> {
    systems_with_sysid(&login().ok_or(SIGN_IN_FIRST)?, sys_id)
}

/// `rr`'s talkgroups as rows to merge, and where they're from. Err: it has none (an empty
/// answer isn't taken as every talkgroup gone).
fn rows_of(rr: &RrSystem) -> Result<(Vec<TalkgroupRow>, Origin), String> {
    if rr.talkgroups.is_empty() {
        return Err(format!("RadioReference lists no talkgroups for system {}.", rr.sid));
    }
    let from = Origin { kind: OriginKind::RadioReference, name: format!("RadioReference system {}", rr.sid), ..Default::default() };
    Ok((rr.talkgroups.iter().cloned().map(|tg| TalkgroupRow { tg, ..TalkgroupRow::default() }).collect(), from))
}

/// What [`update`] would do to system `short_name` from RadioReference system `sid`: asked of
/// RadioReference now, nothing linked or kept.
pub fn preview(ctx: &Ctx, short_name: &str, sid: u32) -> Result<Preview, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    crate::runtime::system_named(ctx, short_name)?;
    let rr = system(&login, sid)?;
    let p = preview_of(ctx, short_name, &rr)?;
    *SHOWN.lock().unwrap() = Some(Shown { at: Instant::now(), rr });
    Ok(p)
}

/// [`preview`], of what RadioReference gave (`rr`).
fn preview_of(ctx: &Ctx, short_name: &str, rr: &RrSystem) -> Result<Preview, String> {
    let id = crate::runtime::system_named(ctx, short_name)?;
    let (rows, from) = rows_of(rr)?;
    let (talkgroups, changes) = crate::runtime::preview_talkgroups(ctx, id, rows, from);
    let sys = ctx.config.lock().unwrap().systems.iter().find(|s| s.id == id).cloned().ok_or("Only a trunked system has a RadioReference system.")?;
    let mut named = sys.clone();
    name_sites(&mut named, &rr.sites);
    let sites = sys.sites.iter().zip(&named.sites).enumerate().filter(|(_, (a, b))| a.name != b.name).map(|(index, (a, b))| SiteNamed { index, was: a.name.clone(), name: b.name.clone() }).collect();
    Ok(Preview { sid: rr.sid, name: rr.name.clone(), city: rr.city.clone(), merged: trunk_core::trunk::Merged::of(&changes), changes, talkgroups, sites })
}

/// Link system `short_name` to RadioReference system `sid` and take its talkgroups (merged:
/// [`crate::runtime::merge_talkgroups`]) and its sites' names ([`name_sites`]) now. Kept
/// either way (an error too), and every interface told.
pub fn update(ctx: &Ctx, short_name: &str, sid: u32) -> Result<Updated, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    let id = crate::runtime::system_named(ctx, short_name)?;
    let at = crate::clock::unix_s() as u64;
    // (What a preview just showed, once: the next asks again.)
    let shown = SHOWN.lock().unwrap().take_if(|s| s.rr.sid == sid).and_then(|s| s.of(sid));
    let taken = shown.map_or_else(|| system(&login, sid), Ok).and_then(|rr| {
        let (rows, from) = rows_of(&rr)?;
        let merged = crate::runtime::merge_talkgroups(ctx, id, rows, from);
        let mut sites_named = 0;
        crate::server::edit_config(ctx, |c| {
            if let Some(s) = c.systems.iter_mut().find(|s| s.id == id) {
                let keep_updated = s.radio_reference.as_ref().is_some_and(|l| l.sid == sid && l.keep_updated);
                s.radio_reference = Some(RadioReferenceLink { sid, keep_updated });
                sites_named = name_sites(s, &rr.sites);
            }
        })?;
        Ok(Updated { sid, at, merged, sites_named, ..Default::default() })
    });
    let u = taken.clone().unwrap_or_else(|e| Updated { sid, at, error: Some(e), ..Default::default() });
    record(id, u);
    publish(&ctx.hub, status(ctx));
    match &taken {
        Ok(u) => log::info!("{short_name}: talkgroups from RadioReference system {sid}: {} added, {} updated, {} of yours kept, {} removed", u.merged.added, u.merged.updated, u.merged.kept, u.merged.removed),
        Err(e) => log::warn!("{short_name}: not updated from RadioReference: {e}"),
    }
    taken
}

/// Each system kept updated whose day is up, updated (signed in only). Every few minutes.
pub fn keep_updated(ctx: &Ctx) {
    if login().is_none() {
        return;
    }
    let now = crate::clock::unix_s() as u64;
    let due_now: Vec<(trunk_core::trunk::SystemId, String, u32)> = {
        let cfg = ctx.config.lock().unwrap();
        cfg.systems.iter().filter_map(|s| s.radio_reference.as_ref().filter(|l| l.keep_updated && l.sid > 0).map(|l| (s.id, s.short_name.clone(), l.sid))).collect()
    };
    for (id, short_name, sid) in due_now {
        let last = with_updates(|m| m.get(&id.0).filter(|u| u.sid == sid).map_or(0, |u| u.at));
        if due(last, now) {
            let _ = update(ctx, &short_name, sid);
        }
    }
    let channels_now: Vec<(trunk_core::trunk::SystemId, String, Vec<u32>)> = {
        let cfg = ctx.config.lock().unwrap();
        cfg.conventional.iter().filter_map(|v| v.radio_reference.as_ref().filter(|l| l.keep_updated && !l.subcats.is_empty()).map(|l| (v.id, v.short_name.clone(), l.subcats.clone()))).collect()
    };
    for (id, short_name, subcats) in channels_now {
        let last = with_updates(|m| m.get(&id.0).filter(|u| u.sid == 0).map_or(0, |u| u.at));
        if due(last, now) {
            let _ = update_channels(ctx, &short_name, &subcats);
        }
    }
}

/// Link conventional system `short_name` to RadioReference subcategories `subcats` and add their
/// channels now ([`merge_channels`]): not while its channels are a linked channel file's (that
/// file is theirs). Kept either way, and every interface told.
pub fn update_channels(ctx: &Ctx, short_name: &str, subcats: &[u32]) -> Result<Updated, String> {
    let login = login().ok_or(SIGN_IN_FIRST)?;
    let (id, file) = {
        let cfg = ctx.config.lock().unwrap();
        let v = cfg.conventional.iter().find(|v| v.short_name == short_name).ok_or_else(|| format!("no conventional system is named {short_name:?}"))?;
        (v.id, !v.channel_file.trim().is_empty())
    };
    let at = crate::clock::unix_s() as u64;
    let subcats: Vec<u32> = subcats.iter().copied().filter(|&s| s > 0).collect();
    let taken = (|| {
        if file {
            return Err("Its channels are a channel file's: unlink the file to take RadioReference's here.".to_string());
        }
        if subcats.is_empty() {
            return Err("Which RadioReference subcategory? Its number, or its page's address.".into());
        }
        let mut new = Vec::new();
        let mut skipped = 0;
        for &scid in &subcats {
            let (rows, s) = subcat_channels(&login, scid)?;
            new.extend(rows);
            skipped += s;
        }
        if new.is_empty() {
            return Err(format!("RadioReference lists no channels this recorder records there{}.", if skipped > 0 { format!(" ({skipped} in other modes)") } else { String::new() }));
        }
        let mut merged = trunk_core::trunk::Merged::default();
        crate::server::edit_config(ctx, |c| {
            if let Some(v) = c.conventional.iter_mut().find(|v| v.id == id) {
                merged = merge_channels(&mut v.channels, new);
                let keep_updated = v.radio_reference.as_ref().is_some_and(|l| l.keep_updated);
                v.radio_reference = Some(RadioReferenceChannels { subcats: subcats.clone(), keep_updated });
            }
        })?;
        Ok(Updated { sid: 0, subcats: subcats.clone(), at, merged, sites_named: 0, error: None })
    })();
    let u = taken.clone().unwrap_or_else(|e| Updated { subcats: subcats.clone(), at, error: Some(e), ..Default::default() });
    record(id, u);
    publish(&ctx.hub, status(ctx));
    match &taken {
        Ok(u) => log::info!("{short_name}: channels from RadioReference: {} added, {} already here", u.merged.added, u.merged.kept),
        Err(e) => log::warn!("{short_name}: not updated from RadioReference: {e}"),
    }
    taken
}

/// Name `sys`'s sites as RadioReference does (`sites`), each found by its expected RFSS and site
/// or a control channel ([`site_name`]): a site with no name given, or one whose name is still
/// RadioReference's (renamed there); never one the user named, nor two sites one name. How many.
pub fn name_sites(sys: &mut System, sites: &[RrSite]) -> usize {
    let mut n = 0;
    for i in 0..sys.sites.len() {
        let site = &sys.sites[i];
        if sys.given_site_name(site).is_some() && !sys.site_named_by_radio_reference(site) {
            continue;
        }
        let e = &site.expect;
        let Some(name) = site_name(sites, e.rfss.map(|r| r as u8), e.site.map(|s| s as u16), &site.control_channels_hz).map(clean) else { continue };
        if name.is_empty() || name == site.name.trim() || sys.sites.iter().enumerate().any(|(j, o)| j != i && o.name.trim() == name) {
            continue;
        }
        (sys.sites[i].name, sys.sites[i].radio_reference_name) = (name.clone(), name);
        n += 1;
    }
    n
}

/// A site name as a config keeps one: on one line, without what a folder name can't hold.
fn clean(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-")
}

/// Whether a system kept updated is due again: taken at `last` (Unix s; 0: never), now `now`.
pub fn due(last: u64, now: u64) -> bool {
    last == 0 || now >= last.saturating_add(UPDATE_EVERY_S)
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
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(concat!("trunk-pro/", env!("CARGO_PKG_VERSION")))
        // (A fault is an HTTP 500 with its reason in the body: read it.)
        .http_status_as_error(false)
        .build()
        .into();
    let unreachable = |e: ureq::Error| format!("Couldn't reach RadioReference ({e}).");
    let mut r = agent
        .post(ENDPOINT)
        .header("Content-Type", "text/xml; charset=utf-8")
        .header("SOAPAction", format!("\"{NS}#{op}\""))
        .send(envelope(op, args, login))
        .map_err(unreachable)?;
    let status = r.status().as_u16();
    let body = r.body_mut().with_config().limit(32 << 20).read_to_vec().map_err(unreachable)?;
    let text = decode(&body);
    if status != 200 {
        // (Its reason, if it gave one.)
        return Err(Document::parse(&text).ok().and_then(|d| fault(&d)).unwrap_or_else(|| format!("RadioReference answered HTTP {status}.")));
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
/// talkgroup matched) stays as it is, whatever RadioReference names it; the others are added at
/// the end. What it did (none renamed or dropped).
pub fn merge_channels(old: &mut Vec<Channel>, new: Vec<Channel>) -> trunk_core::trunk::Merged {
    let key = |c: &Channel| ((c.freq_hz / 10.0).round() as i64, c.code.to_ascii_lowercase(), c.slot, c.match_talkgroup);
    let mut m = trunk_core::trunk::Merged::default();
    for c in new {
        match old.iter().find(|o| key(o) == key(&c)) {
            Some(o) if o.name != c.name || o.description != c.description => m.kept += 1,
            Some(_) => {}
            None => {
                old.push(c);
                m.added += 1;
            }
        }
    }
    m
}

/// A talkgroup's mode as a talkgroup list writes it, from RadioReference's mode
/// (`D`, `T`, `A`; with `E`/`e` already, or not) and its encryption (`enc`: 0
/// none, 1 some, 2 all): as a pasted table reads (web `rrMode`).
fn mode(rr: &str, enc: u32) -> String {
    let m = rr.trim();
    let m = if m.is_empty() { "D" } else { m };
    if enc == 0 || m.ends_with(['E', 'e']) {
        return m.to_string();
    }
    match m {
        "D" | "T" | "A" => format!("{m}{}", if enc >= 2 { "E" } else { "e" }),
        _ if enc >= 2 => "E".into(),
        _ => m.to_string(),
    }
}

/// The name RadioReference gives `site` (a config site whose identity, heard or
/// expected, is `rfss`/`site_number`, on control channels `ccs`): the RadioReference site of
/// that RFSS and site number, else the one with one of its control channels.
pub fn site_name<'a>(sites: &'a [RrSite], rfss: Option<u8>, site_number: Option<u16>, ccs: &[f64]) -> Option<&'a str> {
    let by_id = (rfss.is_some() || site_number.is_some()).then(|| sites.iter().find(|s| s.site.is_some() && s.site == site_number && (rfss.is_none() || s.rfss == rfss))).flatten();
    let by_freq = || sites.iter().find(|s| ccs.iter().any(|c| s.has_freq(*c)));
    by_id.or_else(by_freq).map(|s| s.name.as_str()).filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(site_name(&sites, Some(1), Some(7), &[]), Some("North Simulcast"), "by its RFSS and site");
        assert_eq!(site_name(&sites, None, None, &[857_987_500.0]), Some("North Simulcast"), "by a control channel");
        assert_eq!(site_name(&sites, Some(1), Some(8), &[851e6]), None);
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
    }

    /// Sites take RadioReference's names: a site with none given, or one whose name is still
    /// RadioReference's; never one you named, nor two one name.
    #[test]
    fn sites_named_as_radioreference_names_them_unless_you_did() {
        let mut c = trunk_app::config::Config::from_json(&serde_json::json!({ "systems": [{ "shortName": "dcfd", "type": "p25", "sites": [
            { "name": "dcfd", "controlChannelsHz": [857_987_500.0] },
            { "name": "Mine", "controlChannelsHz": [858_987_500.0] },
            { "name": "dcfd-1-3", "controlChannelsHz": [859_987_500.0], "expect": { "rfss": 1, "site": 3 } },
            { "name": "Old Name", "radioReferenceName": "Old Name", "controlChannelsHz": [860_987_500.0] },
            { "name": "dcfd-2", "controlChannelsHz": [861_987_500.0] },
        ] }] }).to_string()).unwrap();
        let rr = |name: &str, site: u16, hz: u64| RrSite { rfss: Some(1), site: Some(site), name: name.into(), freqs: vec![RrFreq { hz, ..Default::default() }], ..Default::default() };
        let sites = [rr("North / Simulcast", 1, 857_987_500), rr("Theirs", 2, 858_987_500), rr("East", 3, 1), rr("New Name", 4, 860_987_500), rr("East", 5, 861_987_500)];
        let sys = &mut c.systems[0];
        assert_eq!(name_sites(sys, &sites), 3);
        let names: Vec<(&str, &str)> = sys.sites.iter().map(|s| (s.name.as_str(), s.radio_reference_name.as_str())).collect();
        assert_eq!(names, [("North - Simulcast", "North - Simulcast"), ("Mine", ""), ("East", "East"), ("New Name", "New Name"), ("dcfd-2", "")]);
        assert!(sys.site_named_by_radio_reference(&sys.sites[0]));
        assert_eq!(name_sites(sys, &sites), 0, "again: nothing new");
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
        let m = merge_channels(&mut have, ch.clone());
        assert_eq!((m.added, m.kept, have.len(), have[0].name.as_str()), (3, 1, 4, "Mine"));
        assert_eq!(merge_channels(&mut have, ch), trunk_core::trunk::Merged { kept: 1, ..Default::default() });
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
        let ctx = crate::runtime::test_ctx(&dir.join("capture"));
        let id = crate::runtime::system_named(&ctx, "ohmarcs").unwrap();
        let csv = |t: &str| trunk_core::trunk::parse_rows(&format!("Decimal,Alpha Tag\n{t}"));
        crate::runtime::set_names(&ctx, id, csv("101,Old Fire\n102,EMS\n103,Gone\n"), Some(Origin { kind: OriginKind::RadioReference, ..Default::default() })).unwrap();
        crate::runtime::set_talkgroup(&ctx, id, 102, trunk_app::protocol::TalkgroupEdit { alpha_tag: Some("My EMS".into()), ..Default::default() }).unwrap();
        let kept = || ctx.names.lock().unwrap()[&id].talkgroups.clone();
        let (before, cfg) = (kept(), ctx.config.lock().unwrap().clone());
        let rr = RrSystem { sid: 1, name: "MARCS".into(), talkgroups: csv("101,Fire\n102,EMS\n104,New\n").into_iter().map(|r| r.tg).collect(), ..Default::default() };
        let p = preview_of(&ctx, "ohmarcs", &rr).unwrap();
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

    #[test]
    fn kept_a_day() {
        assert!(due(0, 1_000));
        assert!(!due(1_000, 1_000 + UPDATE_EVERY_S - 1));
        assert!(due(1_000, 1_000 + UPDATE_EVERY_S));
    }
}
