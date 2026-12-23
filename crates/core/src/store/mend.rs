//! When the file with the mail is damaged: a new one is begun, and what is
//! only on this computer is taken from the old one as far as it can be read.
//! The mail is on the servers, and comes from there.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};

use super::{R, Store, e};
use crate::when;

thread_local! {
    /// What this thread has read since it was asked last.
    static DAMAGED: Cell<bool> = const { Cell::new(false) };
}
/// A file that says that the one with the mail is to be mended.
static MARK: OnceLock<PathBuf> = OnceLock::new();

/// Seconds that a damaged one is kept, and how many.
const KEEP: i64 = 30 * 24 * 3600;
const MOST_KEPT: usize = 3;

/// Each before those that point at it.
const KEPT: [&str; 14] = [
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
    "sorted",
    "drafts",
    "outbox",
    // The files that a draft has from a message
    "bodies",
];

/// Remembers it if this says that the file is damaged.
pub fn heard(x: &rusqlite::Error) -> bool {
    let bad = matches!(x, rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase));
    if bad {
        DAMAGED.set(true);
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
    // Those that were damaged, in case there was more to save in them
    let all = put_aside(path);
    let newer = all.len().saturating_sub(MOST_KEPT);
    for (i, (at, old)) in all.iter().enumerate() {
        if i < newer || when::now() - at > KEEP {
            remove(old);
        }
    }
    let _ = MARK.set(mark(path));
}

/// The damaged ones beside it, the oldest first, and when each was put there.
fn put_aside(path: &Path) -> Vec<(i64, PathBuf)> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_stem()) else { return vec![] };
    let begins = format!("{}.damaged-", name.to_string_lossy());
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut v: Vec<(i64, PathBuf)> =
        files.filter_map(|f| Some((f.file_name().to_str()?.strip_prefix(&begins)?.parse().ok()?, f.path()))).collect();
    v.sort();
    v
}

/// What was in them is to be gone from this computer.
pub fn forget(path: &Path) {
    put_aside(path).iter().for_each(|(_, p)| remove(p));
}

pub fn is_marked(path: &Path) -> bool {
    path.exists() && mark(path).exists()
}

/// Whether something has said so in this thread since it was asked last.
pub fn was_heard() -> bool {
    DAMAGED.replace(false)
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

/// The file with the mail is there, or there is none: what was not done when
/// the computer stopped is done now.
pub fn settle(path: &Path) -> R<()> {
    if !path.exists() {
        if new_one(path).exists() && !put_aside(path).is_empty() {
            return change_places(path);
        }
        clear_mark(path);
    }
    Ok(())
}

pub fn clear_mark(path: &Path) {
    let _ = std::fs::remove_file(mark(path));
}

fn new_one(path: &Path) -> PathBuf {
    path.with_extension("mended")
}

/// The new one takes the place of the old. It is whole and on the disk before
/// the old one is moved, so when this ends halfway it can be gone on with.
fn change_places(path: &Path) -> R<()> {
    let said = |e: std::io::Error| e.to_string();
    if path.exists() {
        let last = put_aside(path).last().map_or(0, |l| l.0);
        std::fs::rename(path, path.with_extension(format!("damaged-{}", when::now().max(last + 1)))).map_err(said)?;
    }
    // What has not been moved into the old one yet belongs with it, and would
    // spoil the new one
    if let Some((_, old)) = put_aside(path).last() {
        match std::fs::rename(beside(path, "-wal"), beside(old, "-wal")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(said(e)),
            _ => {}
        }
    }
    let _ = std::fs::remove_file(beside(path, "-shm"));
    std::fs::rename(new_one(path), path).map_err(said)?;
    clear_mark(path);
    Ok(())
}

pub fn mend(path: &Path, key: &str) -> R<Store> {
    let new = new_one(path);
    remove(&new);
    let whole = {
        let s = Store::connect(&new, key)?;
        let whole = take(path, key, &s).map_err(e)?;
        s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").map_err(e)?;
        whole
    };
    change_places(path)?;
    if whole && let Some((_, old)) = put_aside(path).last() {
        remove(old);
    }
    was_heard();
    Store::connect(path, key)
}

/// What cannot be read is lost, unless it is only that another program has the
/// file just now.
fn lost(x: rusqlite::Error) -> rusqlite::Result<bool> {
    match x {
        rusqlite::Error::SqliteFailure(f, _) if matches!(f.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Err(x),
        _ => Ok(false),
    }
}

/// False when something could not be read. It is an error when it could not be
/// written: then the old one stays where it is.
fn take(path: &Path, key: &str, to: &Store) -> rusqlite::Result<bool> {
    let c = to.c();
    // A row can point at one that is lost
    c.execute_batch("PRAGMA foreign_keys = OFF; BEGIN; DELETE FROM numbers;")?;
    let mut whole = true;
    for table in KEPT {
        let only = match table {
            "bodies" => {
                "WHERE hash IN (SELECT json_extract(draft, '$.source') FROM drafts UNION SELECT json_extract(draft, '$.source') FROM outbox)"
            }
            _ => "",
        };
        // From both ends, as the damage may be between them
        for how in ["", " ORDER BY 1 DESC"] {
            // Anew each time: after one page that is damaged, nothing more can
            // be read the same way
            let done = match Store::unlock(path, key) {
                Ok(from) => copy(&from, &c, table, &format!("{only}{how}"))?,
                // With no file to read there is nothing to go by
                Err(x)
                    if matches!(
                        x.sqlite_error_code(),
                        Some(ErrorCode::CannotOpen | ErrorCode::PermissionDenied | ErrorCode::SystemIoFailure)
                    ) =>
                {
                    return Err(x);
                }
                Err(x) => lost(x)?,
            };
            if done {
                break;
            }
            whole = false;
        }
    }
    // What waits to be sent from an account that is lost becomes a draft, and
    // drafts wait for the first account that there is
    c.execute_batch(
        "DELETE FROM folders WHERE account NOT IN (SELECT id FROM accounts);
         UPDATE folders SET validity = 0, floor = 0;
         DELETE FROM rules WHERE folder NOT IN (SELECT id FROM folders) OR account NOT IN (SELECT id FROM accounts);
         DELETE FROM awaits WHERE account NOT IN (SELECT id FROM accounts);
         DELETE FROM sorted WHERE account NOT IN (SELECT id FROM accounts);
         INSERT INTO drafts(account, draft, changed) SELECT account, draft, unixepoch() FROM outbox WHERE account NOT IN (SELECT id FROM accounts);
         DELETE FROM outbox WHERE account NOT IN (SELECT id FROM accounts);
         UPDATE drafts SET account = COALESCE((SELECT MIN(id) FROM accounts), account) WHERE account NOT IN (SELECT id FROM accounts);
         INSERT INTO numbers SELECT 1000000 + MAX((SELECT COALESCE(MAX(last), 0) FROM numbers), (SELECT COALESCE(MAX(id), 0) FROM outbox), (SELECT COALESCE(MAX(id), 0) FROM drafts));
         DELETE FROM numbers WHERE last < (SELECT MAX(last) FROM numbers);
         COMMIT; PRAGMA foreign_keys = ON;",
    )?;
    Ok(whole)
}

/// False when it could not be read to its end.
fn copy(from: &Connection, to: &Connection, table: &str, how: &str) -> rusqlite::Result<bool> {
    let _ = from.execute_batch("PRAGMA query_only = ON; PRAGMA temp_store = MEMORY;");
    let mut q = match from.prepare(&format!("SELECT * FROM {table} {how}")) {
        Ok(q) => q,
        Err(x) => return lost(x),
    };
    let names: Vec<String> = q.column_names().map(String::from).collect();
    let marks = vec!["?"; names.len()].join(", ");
    let mut put = to.prepare(&format!("INSERT OR IGNORE INTO {table}({}) VALUES({marks})", names.join(", ")))?;
    let mut rows = match q.query([]) {
        Ok(r) => r,
        Err(x) => return lost(x),
    };
    loop {
        let r = match rows.next() {
            Ok(None) => return Ok(true),
            Ok(Some(r)) => (0..names.len()).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>(),
            Err(x) => return lost(x),
        };
        let Ok(values) = r else { return Ok(false) };
        put.execute(params_from_iter(values))?;
    }
}
