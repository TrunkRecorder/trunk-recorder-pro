//! What the app installs from a registry: plugins ([`crate::plugins::store`],
//! github.com/TrunkRecorder/plugins) and interfaces
//! ([`crate::interfaces::store`], github.com/TrunkRecorder/interfaces). Both
//! work the same way, and this is the part they share:
//!
//! - **The list** ([`Registry`]): the registry's `index.json` when it can be
//!   fetched; else the one fetched last (kept in the config folder); else the
//!   copy built into this version. [`Shelf`] keeps it a while and runs
//!   installs, telling the browsers how each goes.
//! - **Installing**: a download is checked against the SHA-256 the registry
//!   pinned ([`download`]), unpacked beside where it goes, plain files only and
//!   nothing outside ([`unpack`]), checked by the caller, and only then moved
//!   into place, the old copy kept until that worked ([`put_in_place`]).
//!   Where it came from is kept beside it ([`Provenance`]).
//! - **Releases that aren't listed** ([`Release`]): a GitHub release's files,
//!   checked against its own `SHA256SUMS`. That proves they arrived intact,
//!   not that anyone reviewed them, and the interface says so. The recorder's own
//!   ([`crate::update`]) is fetched the same way.

use trunk_app::protocol::{StoreKind, ToClient};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use trunk_app::files::{self, Doing, Problem};
pub use trunk_app::versions::newer;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use trunk_app::backoff::{Backoff, Every};

use crate::http;
use crate::runtime::{publish, Hub};
use crate::toolkit::sha256_hex;

/// What an archive may unpack to, in all.
const MAX_UNPACKED: u64 = 1 << 30;
/// How often a list is fetched again, when it's asked for.
const FETCHED: Every = Every::new(Duration::from_secs(15 * 60), Backoff::fixed(Duration::from_secs(60)));

/// The versions of an API (the plugins', the interfaces') this recorder takes: what decides
/// whether something written for one of them runs here, and what's said of one that doesn't,
/// wherever it's from (a listing, an executable or a folder of the user's own).
pub struct Api {
    /// Whose it is: "plugin", "interface".
    pub of: &'static str,
    /// The oldest one may be written for and still work here (never 0: that's one that doesn't say).
    pub oldest: u32,
    /// This recorder's.
    pub version: u32,
}

/// How something written for one version of an API ([`Api`]) fits this recorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ApiFit {
    Fits,
    /// Older than [`Api::oldest`]: its author has to update it.
    NeedsUpdate,
    /// Newer than [`Api::version`]: it needs a newer recorder.
    NeedsNewer,
}

impl Api {
    pub fn fit(&self, api: u32) -> ApiFit {
        if api < self.oldest {
            ApiFit::NeedsUpdate
        } else if api > self.version {
            ApiFit::NeedsNewer
        } else {
            ApiFit::Fits
        }
    }

    /// What's said of one written for `api` that doesn't fit.
    pub fn why(&self, api: u32) -> Option<String> {
        let Api { of, oldest, version } = self;
        let takes = if oldest == version { format!("{version}") } else { format!("{oldest}–{version}") };
        match self.fit(api) {
            ApiFit::Fits => None,
            ApiFit::NeedsUpdate => Some(format!("Needs an update from its author ({of} API {api}; this recorder takes {takes})")),
            ApiFit::NeedsNewer => Some(format!("Needs a newer Trunk Recorder Pro ({of} API {api}; this recorder takes {takes})")),
        }
    }
}

/// A registry: where its list is, and what this version knows of it.
pub struct Registry {
    pub index_url: &'static str,
    /// The list as last fetched, in the config folder.
    pub cache_file: &'static str,
    /// The registry's `index.json` when this version was built.
    pub built_in: &'static str,
    /// The index format this version reads.
    pub format: u32,
}

/// A registry's `index.json`.
pub trait Index: DeserializeOwned + Default + Clone {
    type Listing: Listed;
    /// What the list is called to the user ("registry", "store").
    const LIST: &'static str;
    /// What it lists, plural ("plugins").
    const KINDS: &'static str;
    fn format(&self) -> u32;
    fn listings(&self) -> &[Self::Listing];
}

/// One entry of a registry's list, as far as the command lines care.
pub trait Listed {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn repository(&self) -> &str;
    fn tier(&self) -> &str;
    fn version(&self) -> &str;
    /// Why this recorder can't install it, when it can't.
    fn unavailable(&self) -> Option<String>;
    /// Said after the description, with its own separator.
    fn note(&self) -> &'static str {
        ""
    }
}

/// A registry's list, and where it came from.
#[derive(Clone, Debug, Serialize)]
pub struct Catalog<I> {
    pub index: I,
    /// "registry" (just fetched) | "saved" (fetched before) | "built-in"
    pub source: &'static str,
    /// When it was fetched, Unix seconds.
    pub fetched: Option<f64>,
    /// Why the registry couldn't be fetched.
    pub problem: Option<String>,
}

impl<I: Index> Catalog<I> {
    pub fn find(&self, id: &str) -> Option<&I::Listing> {
        self.index.listings().iter().find(|l| l.id() == id)
    }

    /// Say on stderr when the list isn't the registry's own.
    pub fn say_source(&self) {
        let problem = self.problem.as_deref().unwrap_or("");
        match self.source {
            "registry" => {}
            "saved" => eprintln!("(The {} couldn't be reached: {problem}. Using the list fetched before.)", I::LIST),
            _ => eprintln!("(The {} couldn't be reached: {problem}. Using the list built into this version.)", I::LIST),
        }
    }

    /// Print the listings whose id, name or description has `text`, each with what is installed
    /// (`installed` gives the version of one, if it is).
    pub fn search(&self, text: &str, installed: &dyn Fn(&str) -> Option<String>) {
        let text = text.to_lowercase();
        let found: Vec<&I::Listing> = self.index.listings().iter().filter(|l| [l.id(), l.name(), l.description()].iter().any(|f| f.to_lowercase().contains(&text))).collect();
        if found.is_empty() {
            println!("No {}{}.", I::KINDS, if text.is_empty() { String::new() } else { format!(" match {text:?}") });
        }
        for l in found {
            let status = match (installed(l.id()), l.unavailable()) {
                (Some(v), _) if newer(l.version(), &v) => format!(" — installed {v}, update available"),
                (Some(v), _) => format!(" — installed {v}"),
                (None, Some(why)) => format!(" — {why}"),
                (None, None) => String::new(),
            };
            println!("{} {} [{}]{status}\n    {}{}\n    {}", l.id(), l.version(), l.tier(), l.description(), l.note(), l.repository());
        }
    }

    /// The newer release of installed `id` (at `have`), if there is one; otherwise says why not on stdout.
    /// `from` is the repository it was installed from when not from the list; `release` finds that one's latest.
    pub fn newer_release(&self, id: &str, have: &str, from: Option<&str>, release: &dyn Fn(&str) -> Result<I::Listing, String>) -> Option<I::Listing>
    where
        I::Listing: Clone,
    {
        let latest = match from {
            None => match self.find(id) {
                Some(l) => l.clone(),
                None => {
                    println!("{id} {have}: not in the {}", I::LIST);
                    return None;
                }
            },
            Some(repo) => match release(repo) {
                Ok(l) => l,
                Err(e) => {
                    println!("{id} {have}: {e}");
                    return None;
                }
            },
        };
        if !newer(latest.version(), have) {
            println!("{id} {have}: up to date");
            return None;
        }
        println!("{id}: {have} → {}", latest.version());
        Some(latest)
    }
}

impl Registry {
    fn cache_path(&self) -> PathBuf {
        crate::paths::data_dir().join(self.cache_file)
    }

    fn parse<I: Index>(&self, text: &str) -> Result<I, String> {
        let index: I = serde_json::from_str(text).map_err(|e| format!("the registry's list isn't readable ({e})"))?;
        if index.format() != self.format {
            return Err(format!("the registry's list is format {}; this version reads {}: update Trunk Recorder Pro", index.format(), self.format));
        }
        Ok(index)
    }

    /// The list: fetched if it can be, else saved or built in.
    pub fn catalog<I: Index>(&self) -> Catalog<I> {
        let problem = match http::get(self.index_url, 10 << 20, Duration::from_secs(15)).and_then(|b| {
            let text = String::from_utf8(b).map_err(|_| "the registry's list isn't text".to_string())?;
            self.parse(&text).map(|i| (text, i))
        }) {
            Ok((text, index)) => {
                // (Only a cache: the list is fetched again next time.)
                let _ = files::make_dir(&crate::paths::data_dir()).and_then(|_| files::write_atomic(&self.cache_path(), text));
                return Catalog { index, source: "registry", fetched: Some(crate::clock::unix_s()), problem: None };
            }
            Err(e) => e,
        };
        if let Ok(text) = std::fs::read_to_string(self.cache_path()) {
            if let Ok(index) = self.parse(&text) {
                let fetched = std::fs::metadata(self.cache_path()).and_then(|m| m.modified()).ok().map(crate::clock::unix_s_of);
                return Catalog { index, source: "saved", fetched, problem: Some(problem) };
            }
        }
        Catalog { problem: Some(problem), ..self.built_in() }
    }

    /// The copy of the list built into this version.
    pub fn built_in<I: Index>(&self) -> Catalog<I> {
        Catalog { index: self.parse(self.built_in).unwrap_or_default(), source: "built-in", fetched: None, problem: None }
    }
}

/// A registry as the running app uses it: its list, kept a while, and the
/// installs under way.
pub struct Shelf<I> {
    registry: &'static Registry,
    /// The list as last fetched, and until when it's used.
    cached: Mutex<Option<(Instant, Catalog<I>)>>,
    fetched: Mutex<Every>,
    /// By what was asked for (an id, or a repository).
    installing: Mutex<BTreeSet<String>>,
}

impl<I: Index> Shelf<I> {
    pub fn new(registry: &'static Registry) -> Shelf<I> {
        Shelf { registry, cached: Mutex::new(None), fetched: Mutex::new(FETCHED), installing: Mutex::new(BTreeSet::new()) }
    }

    /// The list: fetched again when it's old, or when `refresh`.
    pub fn catalog(&self, refresh: bool) -> Catalog<I> {
        let mut c = self.cached.lock().unwrap();
        if let Some((_, cat)) = c.as_ref().filter(|(until, _)| !refresh && Instant::now() < *until) {
            return cat.clone();
        }
        let cat = self.registry.catalog();
        let used_for = self.fetched.lock().unwrap().asked(cat.problem.is_none());
        *c = Some((Instant::now() + used_for, cat.clone()));
        cat
    }

    /// Run install `key` (what was asked for), saying how it goes to
    /// `report` ([`Progress`]: stage "finding", then what `work` reports —
    /// "downloading", "checking", "installing" — then "done" or "failed").
    /// `work` sets the id once it knows it, and returns the notice for
    /// "done". Blocks until done.
    pub fn install(&self, key: &str, report: &dyn Fn(Progress), work: impl FnOnce(&mut String, &dyn Fn(&str, &'static str)) -> Result<String, String>) {
        let say = |id: &str, stage: &'static str, message: Option<&str>| report(Progress { key, id, stage, message });
        if !self.installing.lock().unwrap().insert(key.to_string()) {
            return say("", "failed", Some("That's being installed already."));
        }
        say("", "finding", None);
        let mut id = String::new();
        let r = work(&mut id, &|id, stage| say(id, stage, None));
        self.installing.lock().unwrap().remove(key);
        match r {
            Ok(notice) => say(&id, "done", Some(&notice)),
            Err(e) => say(&id, "failed", Some(&e)),
        }
    }
}

/// How an install goes ([`Shelf::install`]).
pub struct Progress<'a> {
    /// What was asked for: an id, or a repository.
    pub key: &'a str,
    /// What it installs, once known.
    pub id: &'a str,
    /// "finding", "downloading", "checking", "installing", "done", "failed".
    pub stage: &'static str,
    /// For "done" and "failed": what to tell the user.
    pub message: Option<&'a str>,
}

/// Progress told to every browser with control access, as `installProgress`.
pub fn announce(hub: &Hub, kind: StoreKind) -> impl Fn(Progress) + '_ {
    move |p| publish(hub, ToClient::InstallProgress { kind, key: p.key.into(), id: p.id.into(), stage: p.stage, message: p.message.map(String::from) })
}

/// Download `url`, at most `limit` bytes, and check it's what `sha256` says
/// (`what` names it in the error).
pub fn download(url: &str, sha256: &str, limit: u64, what: &str) -> Result<Vec<u8>, String> {
    let data = http::get(url, limit, Duration::from_secs(300))?;
    if sha256_hex(&data) != sha256.to_ascii_lowercase() {
        return Err(format!("The download of {what} doesn't match its checksum, so it wasn't installed. Try again; if it happens again, report it."));
    }
    Ok(data)
}

/// An id is a folder name: nothing that could leave the folder it's in
/// (plugins' and interfaces' alike).
pub fn valid_id(id: &str) -> bool {
    crate::config::Interface::valid_id(id)
}

/// A semantic version: `1.2.3`, `1.2.3-beta.1`.
pub fn valid_version(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let n: Vec<&str> = core.split('.').collect();
    n.len() == 3 && n.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

// ─── Releases on GitHub (unlisted) ─────────────────────────────────────────

/// `owner/repo`, `https://github.com/owner/repo[.git]` or a release page
/// (`…/releases/tag/<tag>`): (owner, repo, the tag if the URL names one).
pub fn parse_github(s: &str) -> Result<(String, String, Option<String>), String> {
    let s = s.trim().trim_end_matches('/');
    let rest = s.strip_prefix("https://github.com/").or_else(|| s.strip_prefix("http://github.com/")).or_else(|| s.strip_prefix("github.com/")).unwrap_or(s);
    let parts: Vec<&str> = rest.split('/').collect();
    let ok = |p: &str| p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && !p.bytes().all(|b| b == b'.');
    if parts.len() < 2 || !ok(parts[0]) || !ok(parts[1]) {
        return Err(format!("{s}: not a GitHub repository (https://github.com/<owner>/<repo>)"));
    }
    let repo = parts[1].trim_end_matches(".git").to_string();
    let tag = match parts.get(2..) {
        Some(["releases", "tag", t]) => Some(t.to_string()),
        _ => None,
    };
    Ok((parts[0].to_string(), repo, tag))
}

/// A GitHub release and its `SHA256SUMS`.
pub struct Release {
    pub owner: String,
    pub repo: String,
    pub tag: String,
    /// Its files' download URLs, by name.
    pub files: BTreeMap<String, String>,
    /// Its `SHA256SUMS`, by file name.
    pub sums: BTreeMap<String, String>,
}

impl Release {
    /// Release `tag` (or the latest) of `repository`, which must have a
    /// `SHA256SUMS` (`made_with` names the workflow that writes one).
    pub fn of(repository: &str, tag: Option<&str>, made_with: &str) -> Result<Release, String> {
        let (owner, repo, url_tag) = parse_github(repository)?;
        let tag = tag.map(str::trim).filter(|t| !t.is_empty()).map(String::from).or(url_tag);
        let rel = release_json(&owner, &repo, tag.as_deref())?;
        let tag = rel["tag_name"].as_str().unwrap_or_default().to_string();
        let files: BTreeMap<String, String> = rel["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
            .collect();
        let sums_url = files.get("SHA256SUMS").ok_or_else(|| format!("{owner}/{repo} {tag} has no SHA256SUMS: it wasn't made with {made_with}"))?;
        let sums = parse_sums(&String::from_utf8_lossy(&http::get(sums_url, 1 << 20, Duration::from_secs(30))?));
        Ok(Release { owner, repo, tag, files, sums })
    }

    pub fn repository(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    /// File `name`'s URL and checksum, when the release has both.
    pub fn asset(&self, name: &str) -> Option<(String, String)> {
        Some((self.files.get(name)?.clone(), self.sums.get(name)?.clone()))
    }

    /// Download file `name` (at most `limit` bytes, `within` so long), checked against the release's SHA256SUMS.
    pub fn fetch(&self, name: &str, limit: u64, within: Duration) -> Result<Vec<u8>, String> {
        let (url, sum) = self.asset(name).ok_or_else(|| format!("{}/{} {} has no {name} (or it isn't in its SHA256SUMS)", self.owner, self.repo, self.tag))?;
        let data = http::get(&url, limit, within)?;
        if sha256_hex(&data) != sum {
            return Err(format!("{name} doesn't match the release's SHA256SUMS"));
        }
        Ok(data)
    }
}

/// How long a plugin's or an interface's file may take to come ([`Release::fetch`]).
pub const FETCH: Duration = Duration::from_secs(120);

/// GitHub's description of release `tag` (or the latest) of `owner/repo`.
fn release_json(owner: &str, repo: &str, tag: Option<&str>) -> Result<Value, String> {
    let github = crate::update::github();
    let api = match tag {
        Some(t) => format!("{github}/repos/{owner}/{repo}/releases/tags/{t}"),
        None => format!("{github}/repos/{owner}/{repo}/releases/latest"),
    };
    let body = http::find(&api, 4 << 20, Duration::from_secs(20))?.ok_or_else(|| format!("{owner}/{repo} has no {} release", tag.unwrap_or("published")))?;
    serde_json::from_slice(&body).map_err(|e| format!("GitHub's answer isn't readable ({e})"))
}

/// The latest release of `repository`: its tag and its page.
pub fn latest_release(repository: &str) -> Result<(String, String), String> {
    let (owner, repo, _) = parse_github(repository)?;
    let rel = release_json(&owner, &repo, None)?;
    match (rel["tag_name"].as_str(), rel["html_url"].as_str()) {
        (Some(tag), Some(url)) => Ok((tag.to_string(), url.to_string())),
        _ => Err(format!("{owner}/{repo}'s latest release has no tag")),
    }
}

fn parse_sums(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let (sum, name) = (p.next()?, p.next()?);
            Some((name.trim_start_matches('*').to_string(), sum.to_ascii_lowercase()))
        })
        .collect()
}

// ─── Installing ────────────────────────────────────────────────────────────

/// Unpack `data` (a .zip, else a .tar.gz) beside `dest`, on the same disk so
/// it can be moved into place. The archive holds one folder (or its files
/// loose): returns the staging folder (removed when dropped) and that folder.
pub fn stage(dest: &Path, data: &[u8], zip: bool) -> Result<(Staging, PathBuf), String> {
    let dir = dest.parent().ok_or("nowhere to install")?;
    // Why it matters which folder: it's beside the config, wherever that is.
    let cant = |p: Problem| format!("Can't install into {}. Plugins and interfaces go beside the config file, so the user Trunk Recorder Pro runs as has to be able to write there. {p}", dir.display());
    files::make_dir(dir).map_err(cant)?;
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let staging = Staging(dir.join(format!(".installing-{name}-{}", files::unique())));
    let _ = files::remove_dir_all(&staging.0);
    files::make_dir(&staging.0).map_err(cant)?;
    unpack(data, zip, &staging.0)?;
    let root = only_folder(&staging.0).unwrap_or_else(|| staging.0.clone());
    Ok((staging, root))
}

/// Removed when dropped: what's left of a failed (or finished) install.
pub struct Staging(PathBuf);

impl Staging {
    /// A new folder at `at`, whose own folder is there.
    pub fn new(at: PathBuf) -> Result<Staging, String> {
        std::fs::create_dir(&at).map_err(|e| Problem::of(Doing::Make, &at, &e))?;
        Ok(Staging(at))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// It stays: someone else sees to it.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = files::remove_dir_all(&self.0);
    }
}

/// The folder in `dir` that's all there is in it: an archive's own.
pub fn only_folder(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    match entries.as_slice() {
        [e] if e.path().is_dir() => Some(e.path()),
        _ => None,
    }
}

/// Move `new` to `dest`, keeping the old `dest` until the move has worked.
pub fn put_in_place(new: &Path, dest: &Path) -> Result<(), String> {
    let old = dest.with_file_name(format!(".old-{}-{}", dest.file_name().unwrap_or_default().to_string_lossy(), files::unique()));
    let _ = files::remove_dir_all(&old);
    let had = dest.exists();
    if had {
        files::rename(dest, &old).map_err(|p| format!("Couldn't replace {}. If it's running, stop recording and try again. {p}", dest.display()))?;
    }
    if let Err(p) = files::rename(new, dest) {
        if had {
            let _ = files::rename(&old, dest);
        }
        return Err(format!("Couldn't install into {}. {p}", dest.display()));
    }
    let _ = files::remove_dir_all(&old);
    Ok(())
}

/// Unpack a .tar.gz (or a .zip) into `into`: plain files and folders only,
/// and nothing that would land outside it.
pub fn unpack(data: &[u8], zip: bool, into: &Path) -> Result<(), String> {
    let bad = |e: &dyn std::fmt::Display| format!("The download isn't a readable archive ({e})");
    // (Read, and not written: a full disk, say.)
    let cant = |e: std::io::Error| match e.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded | ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Problem::of(Doing::Write, into, &e).to_string(),
        _ => bad(&e),
    };
    let mut total = 0u64;
    if zip {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|e| bad(&e))?;
        for i in 0..z.len() {
            let mut f = z.by_index(i).map_err(|e| bad(&e))?;
            let rel = f.enclosed_name().ok_or_else(|| format!("The download has an unsafe path ({})", f.name()))?;
            if f.is_symlink() {
                return Err(format!("The download has a link ({}), which isn't allowed", f.name()));
            }
            let path = into.join(rel);
            if f.is_dir() {
                files::make_dir(&path)?;
                continue;
            }
            total += f.size();
            if total > MAX_UNPACKED {
                return Err("The download unpacks to more than 1 GB".into());
            }
            files::make_parent(&path)?;
            let mut out = files::create(&path)?;
            std::io::copy(&mut f.by_ref().take(MAX_UNPACKED), &mut out).map_err(cant)?;
        }
        return Ok(());
    }
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(data));
    for entry in ar.entries().map_err(|e| bad(&e))? {
        let mut e = entry.map_err(|e| bad(&e))?;
        let kind = e.header().entry_type();
        let name = e.path().map(|p| p.display().to_string()).unwrap_or_default();
        if !(kind.is_file() || kind.is_dir()) {
            if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() || kind.is_gnu_longname() {
                continue;
            }
            return Err(format!("The download has a link or special file ({name}), which isn't allowed"));
        }
        total += e.size();
        if total > MAX_UNPACKED {
            return Err("The download unpacks to more than 1 GB".into());
        }
        // unpack_in refuses paths that leave `into` (false).
        if !e.unpack_in(into).map_err(cant)? {
            return Err(format!("The download has an unsafe path ({name})"));
        }
    }
    Ok(())
}

/// Where an installed copy came from, kept beside it (`.install.json`).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Provenance {
    pub repository: String,
    pub version: String,
    /// From the registry (false: a GitHub release nobody reviewed).
    pub reviewed: bool,
}

const PROVENANCE: &str = ".install.json";

impl Provenance {
    pub fn write(&self, dir: &Path) {
        if let Err(p) = files::write(&dir.join(PROVENANCE), serde_json::to_string_pretty(self).unwrap_or_default()) {
            log::warn!("Where {} came from isn't kept, so it won't be offered updates. {p}", dir.display());
        }
    }

    pub fn read(dir: &Path) -> Option<Provenance> {
        serde_json::from_str(&std::fs::read_to_string(dir.join(PROVENANCE)).ok()?).ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An API's version against this recorder's: from the oldest it takes to its own it fits; older needs an
    /// update from its author, newer a newer recorder; and each that doesn't fit says so. Plugins and
    /// interfaces alike: one that says none (0) is its author's to fix, never a newer recorder's.
    #[test]
    fn api_fit_is_between_the_oldest_and_the_version() {
        for api in [&crate::plugins::API, &crate::interfaces::API, &Api { of: "test", oldest: 3, version: 5 }] {
            assert_eq!([0, api.oldest - 1, api.oldest, api.version, api.version + 1].map(|v| api.fit(v)), [ApiFit::NeedsUpdate, ApiFit::NeedsUpdate, ApiFit::Fits, ApiFit::Fits, ApiFit::NeedsNewer], "{}", api.of);
            assert_eq!(api.why(api.version), None);
            assert!(api.why(0).unwrap().starts_with(&format!("Needs an update from its author ({} API 0", api.of)));
            assert!(api.why(api.version + 1).unwrap().starts_with("Needs a newer Trunk Recorder Pro"));
        }
        assert_eq!(serde_json::to_value(ApiFit::NeedsUpdate).unwrap(), "needsUpdate");
    }

    #[test]
    fn github_urls() {
        let p = |s| parse_github(s).unwrap();
        assert_eq!(p("someone/trunk-plugin-pager"), ("someone".into(), "trunk-plugin-pager".into(), None));
        assert_eq!(p("https://github.com/someone/trunk-plugin-pager.git/"), ("someone".into(), "trunk-plugin-pager".into(), None));
        assert_eq!(p("https://github.com/someone/pager/releases/tag/v1.2.0"), ("someone".into(), "pager".into(), Some("v1.2.0".into())));
        assert!(parse_github("https://example.com").is_err());
        assert!(parse_github("someone").is_err());
        assert!(parse_github("../x/y").is_err());
    }

    #[test]
    fn ids() {
        assert!(valid_id("openmhz") && valid_id("upload-script"));
        assert!(!valid_id("") && !valid_id("../x") && !valid_id("A") && !valid_id("-x") && !valid_id(".old"));
    }

    pub(crate) fn tar_gz(entries: &[(&str, &[u8])], link: Option<&str>) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_entry_type(tar::EntryType::Regular);
            // Written raw: append_data would refuse the unsafe names these tests need.
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        if let Some(target) = link {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            b.append_link(&mut h, "pager/evil", target).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    pub(crate) fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in entries {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    pub(crate) fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("trunk-pro-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn unpacks_safely() {
        let d = temp("ok");
        unpack(&tar_gz(&[("pager-1.0.0/pager", b"bin"), ("pager-1.0.0/README.md", b"hi")], None), false, &d).unwrap();
        assert_eq!(std::fs::read(d.join("pager-1.0.0/pager")).unwrap(), b"bin");
        assert_eq!(only_folder(&d), Some(d.join("pager-1.0.0")));
        for (what, data) in [("escape", tar_gz(&[("../escaped", b"x")], None)), ("link", tar_gz(&[], Some("/etc/passwd")))] {
            let d = temp(what);
            assert!(unpack(&data, false, &d).is_err(), "{what}");
            assert!(!d.parent().unwrap().join("escaped").exists());
        }
    }

    /// A folder that can't be written is that, not a download that's broken.
    #[cfg(unix)]
    #[test]
    fn what_can_t_be_unpacked_there_says_so() {
        use std::os::unix::fs::PermissionsExt;
        // (Root writes anywhere.)
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let d = temp("there");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let e = unpack(&tar_gz(&[("pager", b"bin")], None), false, &d).unwrap_err();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!e.contains("archive") && e.contains(&*d.to_string_lossy()), "{e}");
    }

    #[test]
    fn unpacks_zip() {
        let d = temp("zip");
        unpack(&zip_of(&[("pager-1.0.0/pager.exe", b"exe")]), true, &d).unwrap();
        assert_eq!(std::fs::read(d.join("pager-1.0.0/pager.exe")).unwrap(), b"exe");
    }

    #[test]
    fn stages_beside_and_cleans_up() {
        let d = temp("stage");
        let (staging, root) = stage(&d.join("wall"), &zip_of(&[("wall-1.0.0/index.html", b"hi")]), true).unwrap();
        assert!(root.ends_with("wall-1.0.0") && root.join("index.html").is_file());
        drop(staging);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "the staging folder is gone");
    }

    /// A folder the user can't write to (on the forum: "not authorized to write to the folder").
    #[cfg(unix)]
    #[test]
    fn an_unwritable_folder_is_named_with_what_to_do() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("unwritable");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let e = stage(&d.join("plugins/pager"), &zip_of(&[("pager-1.0.0/pager", b"bin")]), true).err();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        let Some(e) = e else { return }; // root writes anywhere
        assert!(e.starts_with(&format!("Can't install into {}. Plugins and interfaces go beside the config file", d.join("plugins").display())), "{e}");
        // Whose folder it is and who the app runs as, and what to do (one's own: chmod).
        assert!(e.contains("Permission denied") && e.contains(&format!("{} is owned by", d.display())) && e.contains("the app runs as") && e.contains("chmod u+w"), "{e}");
        // A folder that's there but can't be written: the staging folder fails, and the folder is named the same.
        std::fs::create_dir_all(d.join("plugins")).unwrap();
        std::fs::set_permissions(d.join("plugins"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let e = stage(&d.join("plugins/pager"), &zip_of(&[("pager-1.0.0/pager", b"bin")]), true).err().unwrap();
        std::fs::set_permissions(d.join("plugins"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(e.starts_with(&format!("Can't install into {}. ", d.join("plugins").display())), "{e}");
        assert!(e.contains(&format!("{} is owned by", d.join("plugins").display())) && e.contains("chmod u+w"), "{e}");
    }

    #[test]
    fn replaces_only_after_the_move() {
        let d = temp("swap");
        std::fs::create_dir_all(d.join("new")).unwrap();
        std::fs::write(d.join("new/x"), "2").unwrap();
        std::fs::create_dir_all(d.join("pager")).unwrap();
        std::fs::write(d.join("pager/x"), "1").unwrap();
        put_in_place(&d.join("new"), &d.join("pager")).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("pager/x")).unwrap(), "2");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "the old copy is gone");
    }
}
