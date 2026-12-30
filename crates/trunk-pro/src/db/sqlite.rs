//! The SQLite backend: one file, `<data>/trunk-pro.sqlite`, in WAL mode with
//! `synchronous=NORMAL`. The writer's connection is the only one that
//! writes; a small pool of read-only connections answers queries without
//! waiting on it. A lock file beside it keeps a second recorder on the same
//! data folder from becoming a second writer. A file that isn't a database is
//! moved aside (its WAL with it) and a fresh one started.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::types::{Value as Lit, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags, TransactionBehavior};
use trunk_app::files::{Doing, Problem};

use super::schema;
use super::sql::{question_marks, Dialect, Exec, Row, V};
use super::store::{Backend, Store};

/// Read-only connections opened up front, and the most the pool keeps.
const READERS: usize = 2;
/// How often a copy asks for what's pending to be folded in, while readers hold some of it, and how far apart.
const COPY_TRIES: u32 = 20;
const COPY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

/// `path` with `end` after its whole name (`trunk-pro.sqlite-wal`).
pub fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(end);
    name.into()
}

pub struct SqliteBackend {
    path: PathBuf,
    /// The writer's connection (only the writer thread uses it).
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    /// Held while open, so a second recorder on the same data folder runs
    /// with its store off rather than as a second writer.
    lock: Mutex<Option<std::fs::File>>,
}

/// The store in the SQLite database at `path` ([`SqliteBackend::open`]).
pub fn open(path: &Path) -> Result<Store, String> {
    SqliteBackend::open(path).map(|b| Store::new(Box::new(b)))
}

impl SqliteBackend {
    /// Open (creating if need be) the database at `path`, at this build's
    /// schema. A file that is not a sound database, or an older version's
    /// with no way up, is moved aside and a fresh one made. A newer
    /// version's is an error, and left as it is.
    pub fn open(path: &Path) -> Result<SqliteBackend, String> {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        trunk_app::files::make_dir(dir)?;
        let lock = lock(path)?;
        let conn = match open_sound(path) {
            Ok(c) => c,
            Err(OpenError::Corrupt(e)) if path.exists() => {
                let aside = move_aside(path, "corrupt")?;
                log::warn!("Call store: {} is unusable ({e}); moved to {}", path.display(), aside.display());
                open_sound(path).map_err(|e| format!("open {}: {e}", path.display()))?
            }
            // (Nothing is migrated while in development: an older version's store starts afresh.)
            Err(OpenError::Older(v)) => {
                let aside = move_aside(path, &format!("v{v}"))?;
                log::warn!("Call store: {} has schema version {v}, not this build's {}; moved to {} and started afresh", path.display(), schema::SCHEMA_VERSION, aside.display());
                open_sound(path).map_err(|e| format!("open {}: {e}", path.display()))?
            }
            Err(e) => return Err(format!("open {}: {e}", path.display())),
        };
        let readers = (0..READERS).map(|_| open_reader(path)).collect::<rusqlite::Result<Vec<_>>>().map_err(|e| format!("open reader {}: {e}", path.display()))?;
        Ok(SqliteBackend { path: path.to_path_buf(), writer: Mutex::new(conn), readers: Mutex::new(readers), lock: Mutex::new(Some(lock)) })
    }

    #[cfg(test)]
    pub fn readers_pooled(&self) -> usize {
        self.readers.lock().unwrap().len()
    }
}

impl Backend for SqliteBackend {
    fn kind(&self) -> &'static str {
        "sqlite"
    }

    fn location(&self) -> String {
        self.path.display().to_string()
    }

    fn write(&self, f: &mut dyn FnMut(&mut dyn Exec) -> Result<(), String>) -> Result<(), String> {
        let mut conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| format!("could not begin a transaction: {e}"))?;
        f(&mut Lite(&tx))?;
        tx.commit().map_err(|e| format!("commit failed: {e}"))
    }

    /// `f` on a read-only connection from the pool (one opened for the
    /// occasion when all are out).
    fn read(&self, f: &mut dyn FnMut(&mut dyn Exec) -> Result<(), String>) -> Result<(), String> {
        let pooled = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let conn = match pooled {
            Some(c) => c,
            None => open_reader(&self.path).map_err(|e| format!("open reader: {e}"))?,
        };
        let out = f(&mut Lite(&conn));
        let mut pool = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < READERS {
            pool.push(conn);
        }
        out
    }

    fn compact(&self) -> Result<(), String> {
        let conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute_batch("vacuum").map_err(|e| format!("vacuum failed: {e}"))?;
        // (Vacuumed, the whole store went through the WAL: let it go too.)
        conn.query_row("pragma wal_checkpoint(truncate)", [], |_| Ok(())).map_err(|e| format!("checkpoint failed: {e}"))
    }

    fn checkpoint(&self) {
        if let Err(e) = self.writer.lock().unwrap_or_else(|e| e.into_inner()).query_row("pragma wal_checkpoint(truncate)", [], |_| Ok(())) {
            log::warn!("Call store: checkpoint failed: {e}");
        }
    }

    /// `tables` copied to `<name>.backup` beside the store (whole, then
    /// renamed over the last one).
    fn backup(&self, tables: &[&str]) -> Result<Option<String>, String> {
        let to = self.path.with_extension("backup");
        let tmp = self.path.with_extension("backup.tmp");
        let _ = std::fs::remove_file(&tmp);
        let conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("attach database ?1 as b", [tmp.to_string_lossy()]).map_err(|e| e.to_string())?;
        let copied = tables.iter().try_for_each(|t| conn.execute_batch(&format!("create table b.{t} as select * from main.{t}")));
        let _ = conn.execute_batch("detach database b");
        drop(conn);
        copied.map_err(|e| e.to_string())?;
        trunk_app::files::rename(&tmp, &to)?;
        Ok(Some(to.display().to_string()))
    }

    fn files(&self) -> Vec<PathBuf> {
        ["", "-wal", "-shm"].map(|end| beside(&self.path, end)).to_vec()
    }

    /// The file itself, once what's pending is folded into it: as fast as the disk copies, and at once where the
    /// file system shares the blocks. While a reader keeps some of it pending, a copy SQLite makes.
    fn copy(&self, to: &Path) -> Result<(), String> {
        let conn = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let folded = (0..COPY_TRIES).any(|n| {
            if n > 0 {
                std::thread::sleep(COPY_WAIT);
            }
            // (Its first answer: 1 when it couldn't fold it all in.)
            conn.query_row("pragma wal_checkpoint(truncate)", [], |r| r.get::<_, i64>(0)).is_ok_and(|busy| busy == 0)
        });
        // (Whole, then named so: what has its name is never part of one.)
        let tmp = beside(to, ".tmp");
        let _ = std::fs::remove_file(&tmp);
        let made = if folded {
            trunk_app::files::copy(&self.path, &tmp).map(|_| ()).map_err(String::from)
        } else {
            conn.execute("vacuum into ?1", [tmp.to_string_lossy()]).map(|_| ()).map_err(|e| e.to_string())
        };
        drop(conn);
        // (Opened to be written: Windows flushes no other.)
        let kept = made.and_then(|()| std::fs::OpenOptions::new().write(true).open(&tmp).and_then(|f| f.sync_all()).map_err(|e| e.to_string())).and_then(|()| Ok(trunk_app::files::rename(&tmp, to)?));
        kept.inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// Its connections closed (an empty one in memory in the writer's place), then the lock.
    fn let_go(&self) {
        let closed = Connection::open_in_memory().map(|none| *self.writer.lock().unwrap_or_else(|e| e.into_inner()) = none);
        if let Err(e) = closed {
            log::warn!("Call store: not closed: {e}");
        }
        self.readers.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.lock.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn close(&self) {
        // (The planner's statistics, kept current as SQLite advises, on the way out.)
        if let Err(e) = self.writer.lock().unwrap_or_else(|e| e.into_inner()).execute_batch("pragma optimize") {
            log::debug!("Call store: optimize: {e}");
        }
    }
}

/// Statements on a SQLite connection (a transaction's, or a reader's).
struct Lite<'a>(&'a Connection);

fn lit(v: &V) -> Lit {
    match v {
        V::Null => Lit::Null,
        V::Int(i) => Lit::Integer(*i),
        V::Real(r) => Lit::Real(*r),
        V::Bool(b) => Lit::Integer(i64::from(*b)),
        V::Text(t) => Lit::Text(t.clone()),
    }
}

fn value(v: ValueRef) -> V {
    match v {
        ValueRef::Null => V::Null,
        ValueRef::Integer(i) => V::Int(i),
        ValueRef::Real(r) => V::Real(r),
        ValueRef::Text(t) | ValueRef::Blob(t) => V::Text(String::from_utf8_lossy(t).into_owned()),
    }
}

impl Exec for Lite<'_> {
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }

    fn execute(&mut self, sql: &str, ps: &[V]) -> Result<u64, String> {
        let mut st = self.0.prepare_cached(&question_marks(sql)).map_err(|e| e.to_string())?;
        st.execute(params_from_iter(ps.iter().map(lit))).map(|n| n as u64).map_err(|e| e.to_string())
    }

    fn query(&mut self, sql: &str, ps: &[V]) -> Result<Vec<Row>, String> {
        let mut st = self.0.prepare_cached(&question_marks(sql)).map_err(|e| e.to_string())?;
        let n = st.column_count();
        let mut rows = st.query(params_from_iter(ps.iter().map(lit))).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            out.push(Row((0..n).map(|i| r.get_ref(i).map_or(V::Null, value)).collect()));
        }
        Ok(out)
    }

    fn batch(&mut self, sql: &str) -> Result<(), String> {
        self.0.execute_batch(sql).map_err(|e| e.to_string())
    }
}

/// Why the writer's connection could not be opened.
enum OpenError {
    /// The file is not a sound database: it may be moved aside.
    Corrupt(String),
    /// An older version's schema, with no way up: it's moved aside.
    Older(u32),
    /// A newer version's: the file is left alone.
    Newer(u32),
    /// Anything else (busy, disk full): the file is left alone.
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Corrupt(e) | Self::Other(e) => f.write_str(e),
            Self::Older(v) => write!(f, "schema version {v}"),
            Self::Newer(v) => f.write_str(&schema::newer(*v)),
        }
    }
}

impl From<rusqlite::Error> for OpenError {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        match e.sqlite_error_code() {
            Some(NotADatabase | DatabaseCorrupt) => Self::Corrupt(e.to_string()),
            _ => Self::Other(e.to_string()),
        }
    }
}

/// Open the writer's connection: contents sound, pragmas set, schema current.
fn open_sound(path: &Path) -> Result<Connection, OpenError> {
    // (Looked at before anything is set: a newer version's file isn't so much as checkpointed.)
    if let Some(v) = version_at(path).filter(|v| *v > schema::SCHEMA_VERSION) {
        return Err(OpenError::Newer(v));
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // (No integrity check at every start: it reads the whole file, minutes on
    // an SD card for a big store. A file that isn't a database fails below.)
    conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // Checkpoints by size (64 MB of WAL): rarer, so a page changed by many
    // commits is copied into the file once (a busy day: 1.6 GB written
    // against 2.3 at 16 MB; `db::tests::day_write_budget`).
    conn.pragma_update(None, "wal_autocheckpoint", 16384)?;
    conn.pragma_update(None, "journal_size_limit", 64 << 20)?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    match schema::prepare(&conn)? {
        schema::Prepared::Current => Ok(conn),
        schema::Prepared::Older(v) => Err(OpenError::Older(v)),
        schema::Prepared::Newer(v) => Err(OpenError::Newer(v)),
    }
}

/// The schema version of the store at `path`, only read: None for no file, or one that isn't a database.
pub fn version_at(path: &Path) -> Option<u32> {
    open_reader(path).ok()?.query_row("pragma user_version", [], |r| r.get(0)).ok()
}

/// The lock beside `path` (`<name>.lock`), held exclusively while the store
/// is open; an error when another process holds it.
fn lock(path: &Path) -> Result<std::fs::File, String> {
    let name = beside(path, ".lock");
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&name).map_err(|e| Problem::of(Doing::Write, &name, &e))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!("{} {}", super::HELD, path.display())),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("lock {}: {e}", name.display())),
    }
}

/// A read-only connection. It waits up to a second for a lock (a checkpoint
/// resetting the WAL) rather than failing at once.
fn open_reader(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(1))?;
    Ok(conn)
}

/// Rename the database and its `-wal`/`-shm` siblings to `<name>.corrupt-<unix
/// seconds>`, returning the new name of the database file. The siblings move
/// first and the database last; if any rename fails, what already moved is put
/// back and the move has failed, so a fresh database never adopts an old WAL
/// and a WAL's committed data is never deleted. Only a `-shm` that will not
/// rename is removed: it is an index that SQLite rebuilds.
fn move_aside(path: &Path, why: &str) -> Result<PathBuf, String> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let with = |base: &Path, suffix: &str| {
        let mut s = base.as_os_str().to_owned();
        s.push(suffix);
        PathBuf::from(s)
    };
    let aside = with(path, &format!(".{why}-{secs}"));
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let undo = |moved: &[(PathBuf, PathBuf)]| {
        for (from, to) in moved.iter().rev() {
            if let Err(p) = trunk_app::files::rename(to, from) {
                log::warn!("Call store: could not put {} back. {p}", from.display());
            }
        }
    };
    for suffix in ["-wal", "-shm"] {
        let from = with(path, suffix);
        if !from.exists() {
            continue;
        }
        let to = with(&aside, suffix);
        match trunk_app::files::rename(&from, &to) {
            Ok(()) => moved.push((from, to)),
            Err(_) if suffix == "-shm" => {
                trunk_app::files::remove_file(&from).inspect_err(|_| undo(&moved))?;
            }
            Err(p) => {
                undo(&moved);
                return Err(p.into());
            }
        }
    }
    if let Err(p) = trunk_app::files::rename(path, &aside) {
        undo(&moved);
        return Err(p.into());
    }
    Ok(aside)
}





#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{seed_unopenable, Db, TestDir};
    use std::time::Duration;

    fn aside_count(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".corrupt-")).count()
    }

    #[test]
    fn opening_creates_the_file_in_wal_at_the_current_version() {
        let dir = TestDir::new("sqlite-open");
        let store = open(&dir.join("trunk-pro.sqlite")).unwrap();
        assert!(dir.join("trunk-pro.sqlite").exists());
        assert_eq!(store.scalar("pragma user_version"), i64::from(schema::SCHEMA_VERSION));
        assert_eq!(store.texts("pragma journal_mode"), ["wal"]);
        let tables = store.texts("select name from sqlite_master where type='table' order by name");
        assert_eq!(tables, ["call_products", "call_transmissions", "calls", "kept", "meta", "registry", "registry_changes", "series", "stats_hours", "stats_minutes", "systems", "talkgroups", "unit_names", "units"]);
    }

    /// A second opener of the same store (another recorder on the same data
    /// folder) is refused, so there's only ever one writer; once the first
    /// lets go, it opens.
    #[test]
    fn a_second_opener_is_refused_while_the_first_holds_it() {
        let (db, path) = Db::for_test("lock");
        let err = open(&path).err().expect("refused");
        assert!(err.contains("another Trunk Recorder Pro"), "{err}");
        let dir = TestDir::new("db-lock-2");
        let other = dir.join("trunk-pro.sqlite");
        std::fs::copy(&path, &other).unwrap();
        drop(db);
        assert!(open(&other).is_ok());
    }

    /// A version 8 store (v0.3.0's) is upgraded in place: its talkgroups
    /// kept, with no origin, and a table for unit names.
    #[test]
    fn a_version_8_store_is_upgraded_in_place() {
        let dir = TestDir::new("db-v8");
        let path = dir.join("trunk-pro.sqlite");
        let store = open(&path).unwrap();
        store.batch_for_test("insert into systems (id, short_name, kind) values (1, 'a', 'p25');
            insert into talkgroups (system_id, number, alpha_tag, mode, description, tag, category, priority, preferred_nac, preferred_site, ignore, sort_order, comment, origin, origin_name, origin_at)
              values (1, 101, 'Fire', 'D', '', '', '', 1, 0, '', 0, 0, '', 'file', 'x.csv', 5);
            drop table call_products; drop table unit_names; alter table talkgroups drop column origin; alter table talkgroups drop column origin_name; alter table talkgroups drop column origin_at;
            pragma user_version = 8;");
        drop(store);
        let store = open(&path).unwrap();
        assert_eq!((store.scalar("pragma user_version"), aside_count(&dir)), (i64::from(schema::SCHEMA_VERSION), 0), "not set aside");
        assert_eq!(store.talkgroups(1).unwrap().iter().map(|r| (r.tg.alpha_tag.as_str(), r.origin.is_none())).collect::<Vec<_>>(), [("Fire", true)]);
        assert!(store.unit_names(1).unwrap().is_empty());
        assert_eq!(store.scalar("select count(*) from call_products"), 0);
    }

    /// A version 9 store (v0.3.1 to v0.5.2) gains the table for call products, and keeps its rows.
    #[test]
    fn a_version_9_store_is_upgraded_in_place() {
        let dir = TestDir::new("db-v9");
        let path = dir.join("trunk-pro.sqlite");
        let store = open(&path).unwrap();
        store.batch_for_test("insert into systems (id, short_name, kind) values (1, 'a', 'p25'); drop table call_products; pragma user_version = 9;");
        drop(store);
        let store = open(&path).unwrap();
        assert_eq!((store.scalar("pragma user_version"), aside_count(&dir)), (i64::from(schema::SCHEMA_VERSION), 0), "not set aside");
        assert_eq!((store.scalar("select count(*) from systems"), store.scalar("select count(*) from call_products")), (1, 0));
    }

    #[test]
    fn a_corrupt_file_is_moved_aside_and_a_fresh_one_opened() {
        let dir = TestDir::new("db-corrupt");
        let path = dir.join("trunk-pro.sqlite");
        std::fs::write(&path, b"this is not a database").unwrap();
        let store = open(&path).unwrap();
        assert_eq!(store.scalar("pragma user_version"), i64::from(schema::SCHEMA_VERSION));
        assert_eq!(aside_count(&dir), 1);
    }

    /// An older version's store (nothing is migrated) is moved aside and a
    /// fresh one made; one that can't be opened at all leaves the store off.
    #[test]
    fn an_older_version_s_store_is_set_aside_and_made_afresh() {
        let dir = TestDir::new("db-version");
        let path = dir.join("trunk-pro.sqlite");
        drop(open(&path).unwrap());
        rusqlite::Connection::open(&path).unwrap().pragma_update(None, "user_version", 3).unwrap();
        let store = open(&path).unwrap();
        assert_eq!(store.scalar("pragma user_version"), i64::from(schema::SCHEMA_VERSION));
        let aside = std::fs::read_dir(&*dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".v3-")).count();
        assert_eq!(aside, 1, "kept beside, not deleted");
        drop(store);
        let off = dir.join("off.sqlite");
        seed_unopenable(&off);
        assert!(Db::open_or_off(&off, Duration::from_secs(1), 0).is_disabled(), "the recorder carries on with the store off");
    }

    /// A newer version's store, met by an older recorder (an update gone back on), is left exactly as it
    /// is, its unfolded WAL too, and the store is off, saying why. The newer version finds it as it was.
    #[test]
    fn a_newer_version_s_store_is_left_alone() {
        let dir = TestDir::new("db-newer");
        let path = dir.join("trunk-pro.sqlite");
        drop(open(&path).unwrap());
        // (Its writer is still there while this one looks, so what it wrote last is in the WAL.)
        let theirs = Connection::open(&path).unwrap();
        theirs.execute_batch(&format!("pragma user_version = {}; create table later (x); insert into later values (7);", schema::SCHEMA_VERSION + 1)).unwrap();
        let files = || -> Vec<(String, Vec<u8>)> {
            let mut all: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap())).collect();
            // (-shm is only an index of the WAL, which readers mark themselves in.)
            all.retain(|(n, _)| !n.ends_with("-shm"));
            all.sort();
            all
        };
        let before = files();
        assert!(before.iter().any(|(n, b)| n.ends_with("-wal") && !b.is_empty()), "with a WAL");
        let e = open(&path).err().expect("not opened");
        assert!(e.contains("a newer Trunk Recorder Pro made it") && e.contains(&format!("version {}", schema::SCHEMA_VERSION + 1)), "{e}");
        assert!(files() == before, "nothing changed, moved or added");
        // The recorder says so, and goes on with its store off.
        let db = Db::from_settings(&Default::default(), &dir);
        assert!(db.is_disabled() && db.facts().off.is_some_and(|w| w.contains("left as it is")));
        assert!(files() == before);
        assert_eq!(theirs.query_row("select x from later", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
        assert_eq!(version_at(&path), Some(schema::SCHEMA_VERSION + 1));
    }

    /// A copy is the whole store as it was then, whether or not a reader holds some of it pending, and it
    /// opens as the store does; one that can't be made leaves nothing.
    #[test]
    fn a_copy_is_the_whole_store() {
        let dir = TestDir::new("db-copy");
        let path = dir.join("trunk-pro.sqlite");
        let store = open(&path).unwrap();
        let meta = |k: &str| crate::db::Change::Meta { key: k.into(), value: "1".into() };
        store.apply(vec![meta("a")]).unwrap();
        let copy = dir.join("trunk-pro.sqlite.before-9.9.9");
        store.copy(&copy).unwrap();
        // A reader in the middle of something: SQLite makes the copy.
        let reading = Connection::open(&path).unwrap();
        reading.execute_batch("begin; select count(*) from meta").unwrap();
        assert_eq!(reading.query_row("select count(*) from meta where key in ('a', 'b')", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        store.apply(vec![meta("b")]).unwrap();
        let second = dir.join("second");
        store.copy(&second).unwrap();
        drop(reading);
        store.apply(vec![meta("c")]).unwrap();
        assert!(store.copy(&dir.join("nowhere/x")).is_err());
        assert!(!std::fs::read_dir(&*dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".tmp")));
        assert_eq!([&copy, &second].map(|c| version_at(c)), [Some(schema::SCHEMA_VERSION); 2]);
        for (file, has) in [(copy, [true, false, false]), (second, [true, true, false])] {
            let c = open(&file).unwrap();
            assert_eq!(["a", "b", "c"].map(|k| c.meta(k).unwrap().is_some()), has, "{}", file.display());
        }
    }

    /// Handed over, the store can be opened by another while this one is still there, which writes and reads
    /// nothing more (an update's new version, started beside the old).
    #[test]
    fn a_store_let_go_of_is_another_s() {
        let dir = TestDir::new("db-let-go");
        let path = dir.join("trunk-pro.sqlite");
        let db = Db::open(&path, std::time::Duration::ZERO, 0).unwrap();
        let meta = |k: &str| crate::db::Change::Meta { key: k.into(), value: "1".into() };
        assert!(db.send(meta("a")));
        assert!(open(&path).err().is_some_and(|e| e.contains(super::super::HELD)), "a second recorder is refused");
        db.let_go();
        let next = open(&path).unwrap();
        assert!(next.meta("a").unwrap().is_some(), "what was sent is written first");
        assert!(!db.send(meta("b")) && db.flush().is_err() && db.copy(&dir.join("x")).is_err());
        assert!(next.meta("b").unwrap().is_none());
    }

    #[test]
    fn the_reader_pool_keeps_no_more_than_it_opened() {
        let dir = TestDir::new("sqlite-pool");
        let b = SqliteBackend::open(&dir.join("trunk-pro.sqlite")).unwrap();
        // Three at once: the third is opened for the occasion.
        fn nest(b: &SqliteBackend, depth: usize) -> Result<(), String> {
            if depth == 0 {
                return Ok(());
            }
            b.read(&mut |_| nest(b, depth - 1))
        }
        nest(&b, READERS + 1).unwrap();
        assert_eq!(b.readers_pooled(), READERS);
        let store = Store::new(Box::new(b));
        assert_eq!(store.scalar("pragma busy_timeout"), 1000, "a reader waits a second for a lock");
    }

    #[test]
    fn a_path_that_cannot_be_opened_is_not_called_corrupt() {
        let dir = TestDir::new("db-notdir");
        let file = dir.join("a-file");
        std::fs::write(&file, b"x").unwrap();
        assert!(matches!(open_sound(&file.join("trunk-pro.sqlite")), Err(OpenError::Other(_))));
        assert_eq!(aside_count(&dir), 0);
    }

    #[test]
    fn move_aside_keeps_the_wal_and_puts_everything_back_on_failure() {
        let dir = TestDir::new("db-aside");
        let path = dir.join("x.sqlite");
        std::fs::write(&path, b"db").unwrap();
        std::fs::write(dir.join("x.sqlite-wal"), b"wal").unwrap();
        let aside = move_aside(&path, "corrupt").unwrap();
        assert!(!path.exists());
        let mut wal = aside.as_os_str().to_owned();
        wal.push("-wal");
        assert_eq!(std::fs::read(PathBuf::from(wal)).unwrap(), b"wal");
        // The database file is missing, so the final rename fails: the WAL must be back where it was.
        let path2 = dir.join("y.sqlite");
        std::fs::write(dir.join("y.sqlite-wal"), b"wal2").unwrap();
        assert!(move_aside(&path2, "corrupt").is_err());
        assert_eq!(std::fs::read(dir.join("y.sqlite-wal")).unwrap(), b"wal2");
    }
}
