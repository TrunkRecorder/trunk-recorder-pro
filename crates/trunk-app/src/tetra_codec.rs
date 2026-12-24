//! TETRA's speech codec tables, which don't come with the app (ETSI publishes them with EN 300
//! 395-2): where they're looked for, reading them, and what was found. One [`TetraCodec`] holds
//! it all: what Setup is told is what the engine decodes with ([`TetraCodec::tables`], shared with
//! it), so tables put in place while recording are used from the next call on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use trunk_core::tetra::acelp::Tables;
use trunk_core::trunk::CodecTables;

/// The folder they're looked for in, beside the config.
pub const FOLDER: &str = "tetra-codec";

/// The largest a table file in the archive may be, bytes (they are under 100 kB).
const TABLE_MAX: u64 = 1 << 20;

/// What was found, as Setup shows it (`platform.tetraCodec`).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Found {
    pub folder: String,
    pub found: bool,
    /// Why they couldn't be read.
    pub problem: Option<String>,
}

/// What's at the path, to tell a change by: each file's name, time and size.
type Stamp = Vec<(PathBuf, Option<SystemTime>, u64)>;

/// TETRA's codec tables: where they're looked for, and what was found there last.
pub struct TetraCodec {
    path: PathBuf,
    tables: CodecTables,
    /// What was there when last read, and what came of it.
    looked: Mutex<Option<(Stamp, Found)>>,
}

impl TetraCodec {
    /// Looked for at `path`: a folder (beside the config, [`FOLDER`]; or `--tetra-codec`), or the archive itself.
    pub fn new(path: PathBuf) -> Self {
        TetraCodec { path, tables: CodecTables::default(), looked: Mutex::new(None) }
    }

    /// In the folder beside the config at `config_path`.
    pub fn beside(config_path: &Path) -> Self {
        Self::new(config_path.with_file_name(FOLDER))
    }

    /// The tables as found, shared: the engine decodes with them ([`crate::Session::share_codecs`]).
    pub fn tables(&self) -> CodecTables {
        self.tables.clone()
    }

    /// Look again: what's at the path read when it changed since the last look (a file added,
    /// replaced or removed), the tables set or taken away. What's found.
    pub fn look(&self) -> Found {
        let stamp = stamp(&self.path);
        let mut looked = self.looked.lock().unwrap();
        if let Some((_, found)) = looked.as_ref().filter(|(s, _)| *s == stamp) {
            return found.clone();
        }
        let read = tables(&self.path);
        let found = Found { folder: self.path.display().to_string(), found: read.is_ok(), problem: read.as_ref().err().cloned() };
        self.tables.set_acelp(read.ok().map(Arc::new));
        *looked = Some((stamp, found.clone()));
        found
    }
}

/// The path's files (a folder's, not below it), or the file itself.
fn stamp(path: &Path) -> Stamp {
    let of = |p: PathBuf| std::fs::metadata(&p).ok().filter(|m| m.is_file()).map(|m| (p, m.modified().ok(), m.len()));
    let mut s: Stamp = match std::fs::read_dir(path) {
        Ok(dir) => dir.flatten().filter_map(|e| of(e.path())).collect(),
        Err(_) => of(path.to_path_buf()).into_iter().collect(),
    };
    s.sort_by(|a, b| a.0.cmp(&b.0));
    s
}

/// The codec's tables, from ETSI's archive for EN 300 395-2 (a .zip), or a folder holding that, or
/// the two files out of it ([`Tables::FILES`], either case). Nothing else in the archive is read.
pub fn tables(path: &Path) -> Result<Tables, String> {
    if path.is_file() {
        return tables_zip(path);
    }
    let zip = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip"))).min();
    let files = tables_files(path);
    match (files, zip) {
        (Err(_), Some(z)) => tables_zip(&z),
        (files, _) => files,
    }
}

fn tables_zip(path: &Path) -> Result<Tables, String> {
    use std::io::Read;
    let bad = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| bad(&e))?;
    let mut z = zip::ZipArchive::new(file).map_err(|e| bad(&e))?;
    let mut read = |name: &str| -> Result<String, String> {
        let found = z.file_names().find(|n| n.rsplit(['/', '\\']).next().is_some_and(|f| f.eq_ignore_ascii_case(name))).map(str::to_string).ok_or_else(|| bad(&format!("no {name} in it")))?;
        let f = z.by_name(&found).map_err(|e| bad(&e))?;
        let mut data = Vec::new();
        f.take(TABLE_MAX + 1).read_to_end(&mut data).map_err(|e| bad(&e))?;
        if data.len() as u64 > TABLE_MAX {
            return Err(bad(&format!("{name} in it is too large")));
        }
        Ok(String::from_utf8_lossy(&data).into_owned())
    };
    let [lsp, gain] = Tables::FILES;
    Tables::parse(&read(lsp)?, &read(gain)?).map_err(|e| bad(&e))
}

fn tables_files(folder: &Path) -> Result<Tables, String> {
    let read = |name: &str| {
        let path = [name.to_string(), name.to_lowercase()].into_iter().map(|n| folder.join(n)).find(|p| p.exists()).ok_or(format!("{}: no {name}", folder.display()))?;
        // (Its comments may not be UTF-8.)
        std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{}: {e}", path.display()))
    };
    let [lsp, gain] = Tables::FILES;
    Tables::parse(&read(lsp)?, &read(gain)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// The archive's shape, made-up numbers in it.
    fn texts() -> [String; 2] {
        let list = |n: usize| (0..n).map(|i| (i % 900).to_string()).collect::<Vec<_>>().join(",");
        [
            format!("/* x */ static Word16 dico1_clsp[768] = {{ {} }};\nstatic Word16 dico2_clsp[1536] = {{ {} }};\nstatic Word16 dico3_clsp[2048] = {{ {} }};\n", list(768), list(1536), list(2048)),
            format!("static Word16 t_qua_ener[128] = {{ {} }};\n", list(128)),
        ]
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trp-tetra-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn tables_come_from_the_files_or_the_archive() {
        let dir = dir("tables");
        std::fs::create_dir_all(dir.join("files")).unwrap();
        std::fs::create_dir_all(dir.join("zip")).unwrap();
        let [lsp, gain] = texts();
        std::fs::write(dir.join("files/clsp_334.tab"), &lsp).unwrap();
        assert!(tables(&dir.join("files")).unwrap_err().contains("ENER_QUA.TAB"));
        std::fs::write(dir.join("files/ENER_QUA.TAB"), &gain).unwrap();
        let want = tables(&dir.join("files")).unwrap();
        let path = dir.join("zip/en_30039502v010303p0.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (name, text) in [("C-CODE/OTHER.C", "int x;"), ("C-CODE/CLSP_334.TAB", &lsp), ("C-CODE/ENER_QUA.TAB", &gain)] {
            z.start_file(name, o).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        assert!(tables(&path).unwrap() == want && tables(&dir.join("zip")).unwrap() == want);
        // Another archive, and none.
        let other = dir.join("files/other.zip");
        zip::ZipWriter::new(std::fs::File::create(&other).unwrap()).finish().unwrap();
        assert!(tables(&other).unwrap_err().contains("no CLSP_334.TAB"));
        assert!(tables(&dir.join("nowhere")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Put in place while running: the next look finds them, and the engine's tables are them;
    /// taken away, they're gone from both. A look with nothing changed reads nothing again.
    #[test]
    fn what_is_found_is_what_the_engine_has() {
        let dir = dir("look");
        let codec = TetraCodec::new(dir.join("tetra-codec"));
        let engine = codec.tables();
        let found = codec.look();
        assert!(!found.found && found.problem.is_some() && engine.acelp().is_none());
        std::fs::create_dir_all(dir.join("tetra-codec")).unwrap();
        let [lsp, gain] = texts();
        std::fs::write(dir.join("tetra-codec/CLSP_334.TAB"), &lsp).unwrap();
        std::fs::write(dir.join("tetra-codec/ENER_QUA.TAB"), &gain).unwrap();
        let found = codec.look();
        assert!(found.found && found.problem.is_none() && engine.acelp().is_some(), "{found:?}");
        // (Nothing changed: the tables already read are kept, not read again.)
        let before = engine.acelp().unwrap();
        codec.look();
        assert!(Arc::ptr_eq(&before, &engine.acelp().unwrap()));
        std::fs::remove_file(dir.join("tetra-codec/ENER_QUA.TAB")).unwrap();
        assert!(!codec.look().found && engine.acelp().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
