//! When the file with the mail is damaged: a new one is begun, and what is
//! only on this computer is taken from the old one as far as it can be read.
//! The mail is on the servers, and comes from there.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};

use super::{R, Store, e};

static DAMAGED: AtomicBool = AtomicBool::new(false);
/// A file that says that the one with the mail is to be mended.
static MARK: OnceLock<PathBuf> = OnceLock::new();

const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

/// Each before those that point at it.
const KEPT: [&str; 13] = [
    "accounts",
    "folders",
    "senders",
    "templates",
    "groups",
    "searches",
    "replies",
    "rules",
    "awaits",
    "numbers",
    "drafts",
    "outbox",
    // The files that a draft has from a message
    "bodies",
];

/// Remembers it if this says that the file is damaged.
pub fn heard(x: &rusqlite::Error) -> bool {
    let bad = matches!(x, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase));
    if bad {
        DAMAGED.store(true, Ordering::Relaxed);
        if let Some(m) = MARK.get() {
            let _ = std::fs::write(m, "");
        }
    }
    bad
}

fn mark(path: &Path) -> PathBuf {
    path.with_extension("damaged-mark")
}

/// From now on it is written down when the file turns out to be damaged.
pub fn watch(path: &Path) {
    // The last one that was damaged, in case there was more to save in it
    let old = path.with_extension("damaged");
    let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a > KEEP) {
        remove(&old);
    }
    let _ = MARK.set(mark(path));
}

pub fn is_marked(path: &Path) -> bool {
    path.exists() && mark(path).exists()
}

/// Whether something has said so since it was asked last.
pub fn was_heard() -> bool {
    DAMAGED.swap(false, Ordering::Relaxed)
}

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(end);
    p.into()
}

fn remove(path: &Path) {
    for end in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(beside(path, end));
    }
}

pub fn mend(path: &Path, key: &str) -> R<Store> {
    let said = |e: std::io::Error| e.to_string();
    let old = path.with_extension("damaged");
    let new = path.with_extension("mended");
    remove(&old);
    remove(&new);
    let whole = {
        let s = Store::connect(&new, key)?;
        let whole = match Store::unlock(path, key) {
            Ok(from) => take(&from, &s).map_err(e)?,
            Err(_) => false,
        };
        s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").map_err(e)?;
        whole
    };
    // What has not been moved into the file yet belongs with it
    for end in ["-wal", ""] {
        match std::fs::rename(beside(path, end), beside(&old, end)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(said(e)),
            _ => {}
        }
    }
    let _ = std::fs::remove_file(beside(path, "-shm"));
    std::fs::rename(&new, path).map_err(said)?;
    let _ = std::fs::remove_file(mark(path));
    if whole {
        remove(&old);
    }
    was_heard();
    Store::connect(path, key)
}

/// False when something could not be read. It is an error when it could not be
/// written: then the old one stays where it is.
fn take(from: &Connection, to: &Store) -> rusqlite::Result<bool> {
    let _ = from.execute_batch("PRAGMA query_only = ON; PRAGMA temp_store = MEMORY;");
    let c = to.c();
    // A row can point at one that is lost
    c.execute_batch("PRAGMA foreign_keys = OFF; BEGIN; DELETE FROM numbers;")?;
    let mut whole = true;
    for table in KEPT {
        let only = match table {
            "bodies" => "WHERE hash IN (SELECT json_extract(draft, '$.source') FROM drafts)",
            _ => "",
        };
        // From both ends, as the damage may be between them
        if !copy(from, &c, table, only)? {
            whole = false;
            copy(from, &c, table, &format!("{only} ORDER BY 1 DESC"))?;
        }
    }
    c.execute_batch(
        "DELETE FROM folders WHERE account NOT IN (SELECT id FROM accounts);
         UPDATE folders SET validity = 0, floor = 0;
         DELETE FROM rules WHERE folder NOT IN (SELECT id FROM folders) OR account NOT IN (SELECT id FROM accounts);
         DELETE FROM awaits WHERE account NOT IN (SELECT id FROM accounts);
         UPDATE drafts SET account = (SELECT MIN(id) FROM accounts) WHERE account NOT IN (SELECT id FROM accounts);
         DELETE FROM drafts WHERE account IS NULL;
         DELETE FROM outbox WHERE account NOT IN (SELECT id FROM accounts);
         INSERT INTO numbers SELECT 1000000 + MAX((SELECT COALESCE(MAX(last), 0) FROM numbers), (SELECT COALESCE(MAX(id), 0) FROM outbox), (SELECT COALESCE(MAX(id), 0) FROM drafts));
         DELETE FROM numbers WHERE last < (SELECT MAX(last) FROM numbers);
         COMMIT; PRAGMA foreign_keys = ON;",
    )?;
    Ok(whole)
}

/// False when it could not be read to its end.
fn copy(from: &Connection, to: &Connection, table: &str, how: &str) -> rusqlite::Result<bool> {
    let Ok(mut q) = from.prepare(&format!("SELECT * FROM {table} {how}")) else { return Ok(false) };
    let names: Vec<String> = q.column_names().into_iter().map(String::from).collect();
    let marks = vec!["?"; names.len()].join(", ");
    let mut put = to.prepare(&format!("INSERT OR IGNORE INTO {table}({}) VALUES({marks})", names.join(", ")))?;
    let Ok(mut rows) = q.query([]) else { return Ok(false) };
    loop {
        let r = match rows.next() {
            Ok(None) => return Ok(true),
            Ok(Some(r)) => (0..names.len()).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>(),
            Err(_) => return Ok(false),
        };
        let Ok(values) = r else { return Ok(false) };
        put.execute(params_from_iter(values))?;
    }
}
