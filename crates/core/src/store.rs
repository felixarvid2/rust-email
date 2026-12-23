//! The mail on this computer: one file, encrypted with SQLCipher. What the
//! user does is done here at once and waits in a line to be done on the
//! server too, so nothing on the screen waits for the network.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension as _, Row as SqlRow, params, params_from_iter};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::address::{Address, write_list};
use crate::compose::{Built, Draft};
use crate::message::{self, Attachment, Category, Head};
use crate::provider::Provider;
use crate::query::Query;
use crate::trust::Known;
use crate::{files, paper, secrets, tr, when};

mod mend;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    Inbox,
    Sent,
    Archive,
    Trash,
    Junk,
    Drafts,
    /// The user's own folders.
    Other,
}

impl Role {
    pub const ALL: [Self; 7] = [Self::Inbox, Self::Sent, Self::Archive, Self::Trash, Self::Junk, Self::Drafts, Self::Other];

    fn from_number(n: i64) -> Self {
        Self::ALL.into_iter().find(|r| *r as i64 == n).unwrap_or(Self::Other)
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Inbox => tr("Inkorg", "Inbox"),
            Self::Sent => tr("Skickat", "Sent"),
            Self::Archive => tr("Arkiv", "Archive"),
            Self::Trash => tr("Papperskorg", "Trash"),
            Self::Junk => tr("Skräppost", "Spam"),
            Self::Drafts => tr("Utkast på servern", "Drafts on the server"),
            Self::Other => tr("Mapp", "Folder"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub id: i64,
    pub provider: Provider,
    pub email: String,
    pub name: String,
    /// Which of the colours it has.
    pub color: usize,
    pub signature: String,
    /// More addresses that the account can send from, as the user wrote them.
    pub aliases: String,
}

impl Account {
    /// The other addresses.
    pub fn others(&self) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for a in crate::address::parse_list(&self.aliases) {
            if crate::address::valid(&a.email) && ![&self.email].into_iter().chain(&v).any(|o| a.is(o)) {
                v.push(a.email);
            }
        }
        v
    }

    /// Who writes from one of them, or from its own when there is no such.
    pub fn address_of(&self, email: &str) -> Address {
        let other = self.others().into_iter().find(|o| o.eq_ignore_ascii_case(email));
        Address::new(&self.name, &other.unwrap_or_else(|| self.email.clone()))
    }

    /// Which of the others a message came to, or was sent from, or nothing.
    pub fn reached(&self, h: &Head) -> String {
        if let Some(o) = self.others().into_iter().find(|o| h.from.is(o)) {
            return o;
        }
        let all = || h.to.iter().chain(&h.cc);
        if all().any(|a| a.is(&self.email)) {
            return String::new();
        }
        self.others().into_iter().find(|o| all().any(|a| a.is(o))).unwrap_or_default()
    }

    pub fn address(&self) -> Address {
        Address::new(&self.name, &self.email)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    pub id: i64,
    pub account: i64,
    /// As the server writes it.
    pub name: String,
    pub title: String,
    pub role: Role,
    pub unread: usize,
}

impl Folder {
    /// What it is called to the user: the server's own words for those that
    /// all have are seldom theirs.
    pub fn words(&self) -> &str {
        if self.role == Role::Other { &self.title } else { self.role.words() }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub starred: bool,
    pub answered: bool,
}

/// One that has come from the server: its first lines, not yet its words.
#[derive(Debug, Clone)]
pub struct Arrived {
    pub uid: u32,
    pub flags: Flags,
    /// It is being written.
    pub draft: bool,
    pub header: Vec<u8>,
    pub size: u64,
    /// When the server got it, for those without a date that makes sense.
    pub received: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: i64,
    pub account: i64,
    pub folder: i64,
    pub role: Role,
    pub uid: Option<u32>,
    pub thread: i64,
    pub head: Head,
    pub flags: Flags,
    pub size: u64,
    pub snoozed: Option<i64>,
}

/// A file that came with a message.
#[derive(Debug, Clone, PartialEq)]
pub struct Filed {
    pub message: i64,
    pub thread: i64,
    pub date: i64,
    /// Whom it is from, or to when the user has sent it.
    pub who: Address,
    pub sent: bool,
    pub subject: String,
    /// None when the message is too large to have been fetched.
    pub file: Option<Attachment>,
}

/// What is known here of somebody that the user has mail with.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    pub address: Address,
    /// So many letters have come, and when the first of those that are here did.
    pub got: usize,
    pub first: i64,
    /// The user has written there.
    pub written: bool,
    pub blocked: bool,
    /// One of those that the user cares most about.
    pub dear: bool,
    pub recent: Vec<Row>,
    pub files: Vec<Filed>,
}

/// Kinds of files, by what they are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    All,
    Pictures,
    Documents,
    Others,
}

impl Sort {
    fn of(a: &Attachment) -> Self {
        let mime = a.mime.as_str();
        if mime.starts_with("image/") {
            Self::Pictures
        } else if mime.starts_with("text/") || files::document(&a.name) {
            Self::Documents
        } else {
            Self::Others
        }
    }
}

/// A conversation in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub thread: i64,
    pub account: i64,
    /// Those of its messages that are in the view.
    pub messages: Vec<i64>,
    /// What was searched for, if it is not in the last of the conversation.
    pub hit: Option<i64>,
    pub date: i64,
    pub from: Address,
    /// Those who take part, or to whom it was sent.
    pub people: String,
    pub subject: String,
    pub preview: String,
    pub count: usize,
    pub unread: bool,
    pub starred: bool,
    pub files: bool,
    pub answered: bool,
    pub category: Category,
    pub snoozed: Option<i64>,
    /// Sent by the user, and nobody has answered in the time that was given.
    pub unanswered: bool,
    /// What comes to it goes straight to the archive.
    pub muted: bool,
}

/// Words that the user writes again and again.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub id: i64,
    pub name: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Role(Role),
    Folder(i64),
    Starred,
    Snoozed,
    /// Wherever it is, but not in the trash or among the spam.
    Everywhere,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub view: View,
    pub account: Option<i64>,
    pub category: Option<Category>,
    pub unread: bool,
    pub query: Query,
    pub limit: usize,
}

impl Filter {
    pub fn new(view: View) -> Self {
        Self { view, account: None, category: None, unread: false, query: Query::default(), limit: 200 }
    }
}

/// What waits to be done on the server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Op {
    Flag {
        message: i64,
        star: bool,
        on: bool,
    },
    /// `from` and `uid` are where it was on the server. Without a uid it is
    /// found by its id.
    Move {
        message: i64,
        from: i64,
        uid: Option<u32>,
        to: i64,
        message_id: String,
        /// The server's mark for its numbers when `uid` was one of them.
        #[serde(default)]
        validity: u32,
    },
    /// For good: only from the trash.
    Delete {
        from: i64,
        uid: Option<u32>,
        message_id: String,
        #[serde(default)]
        validity: u32,
        /// An old copy of a draft, that Kuvert itself has put there. It may
        /// have gone in some other way, and nobody has to know.
        #[serde(default)]
        own: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    pub id: i64,
    pub op: Op,
}

/// A message on its way out.
#[derive(Debug, Clone, PartialEq)]
pub struct Outgoing {
    pub id: i64,
    pub account: i64,
    pub draft: Draft,
    pub built: Built,
    pub send_at: i64,
    pub error: Option<String>,
}

/// A sender of newsletters, and what has come from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Subscription {
    /// The newest, which says how to get out of it.
    pub newest: Message,
    /// In the last half year, and those of them that nobody has read.
    pub count: i64,
    pub unread: i64,
    /// When one comes, those before it go to the trash.
    pub only_last: bool,
}

/// What a message that was sent is called afterwards.
#[derive(Debug, Clone, PartialEq)]
pub enum Given {
    /// As it was called here.
    Same,
    New(String),
    /// The server gives it a name, but does not say which.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub id: i64,
    pub account: i64,
    pub draft: Draft,
    pub changed: i64,
    /// It was begun in another program, and the id is that of the message.
    pub elsewhere: bool,
}

/// Back to where it was. When the server has begun to count anew its number
/// belongs to another, and it is looked for by its id.
const BACK: &str =
    "UPDATE OR REPLACE messages SET folder = ?2, uid = CASE WHEN ?4 = (SELECT validity FROM folders WHERE id = ?2) THEN ?3 END";

/// Drafts on the server that are not gone on with here.
const ELSEWHERE: &str = "FROM messages m JOIN folders f ON f.id = m.folder WHERE f.role = 5 AND m.hash NOT IN (SELECT COALESCE(json_extract(draft, '$.copy'), '') FROM drafts UNION ALL SELECT COALESCE(json_extract(draft, '$.copy'), '') FROM outbox) AND COALESCE(json_extract(m.head, '$.message_id'), '') NOT IN (SELECT json_extract(draft, '$.mine') FROM drafts WHERE json_extract(draft, '$.mine') != '' UNION ALL SELECT json_extract(draft, '$.mine') FROM outbox WHERE json_extract(draft, '$.mine') != '')";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub inbox: usize,
    /// By the numbers of the categories.
    pub categories: [usize; 3],
    pub snoozed: usize,
    pub drafts: usize,
    pub outbox: usize,
}

/// One connection that writes, and one that only reads, so that what is shown
/// does not wait for what comes. In memory there is only one.
#[derive(Clone)]
pub struct Store {
    write: Arc<Mutex<Connection>>,
    read: Arc<Mutex<Connection>>,
}

type R<T> = Result<T, String>;

fn e(e: rusqlite::Error) -> String {
    if mend::heard(&e) {
        return tr(
            "Mejlen på disken är skadade. Avsluta Kuvert med Ctrl+Q och starta det igen, så lagas de.",
            "The mail on disk is damaged. Quit Kuvert with Ctrl+Q and start it again to mend it.",
        )
        .into();
    }
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
        return tr("Disken är full. Frigör plats, så fortsätter Kuvert.", "The disk is full. Kuvert goes on when there is room.").into();
    }
    format!("{}: {e}", tr("Databasen", "The database"))
}

/// How the file with the mail was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    Whole,
    /// Not to be read with this key, and put aside.
    Locked,
    /// Damaged, and begun anew with what is only here.
    Mended,
}

const TABLES: &str = "
CREATE TABLE accounts(id INTEGER PRIMARY KEY, provider TEXT NOT NULL, email TEXT NOT NULL UNIQUE COLLATE NOCASE, name TEXT NOT NULL, color INTEGER NOT NULL, signature TEXT NOT NULL DEFAULT '');
CREATE TABLE folders(id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, name TEXT NOT NULL, title TEXT NOT NULL, role INTEGER NOT NULL, validity INTEGER NOT NULL DEFAULT 0, floor INTEGER NOT NULL DEFAULT 0, UNIQUE(account, name));
CREATE TABLE messages(id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, folder INTEGER NOT NULL REFERENCES folders ON DELETE CASCADE, uid INTEGER, hash TEXT NOT NULL, thread INTEGER NOT NULL, date INTEGER NOT NULL, sort INTEGER NOT NULL, seen INTEGER NOT NULL, starred INTEGER NOT NULL, answered INTEGER NOT NULL, from_email TEXT NOT NULL, category INTEGER NOT NULL, head TEXT NOT NULL, preview TEXT NOT NULL DEFAULT '', files INTEGER NOT NULL, size INTEGER NOT NULL, snoozed INTEGER, UNIQUE(folder, uid));
CREATE INDEX by_thread ON messages(thread);
CREATE INDEX by_hash ON messages(hash);
CREATE INDEX by_folder ON messages(folder, sort);
CREATE INDEX by_sender ON messages(from_email);
CREATE TABLE bodies(hash TEXT PRIMARY KEY, raw BLOB NOT NULL) WITHOUT ROWID;
CREATE TABLE refs(account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, message_id TEXT NOT NULL, thread INTEGER NOT NULL, PRIMARY KEY(account, message_id)) WITHOUT ROWID;
CREATE VIRTUAL TABLE words USING fts5(subject, people_from, people_to, body, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 0');
CREATE TABLE ops(id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, op TEXT NOT NULL, not_before INTEGER NOT NULL, tries INTEGER NOT NULL DEFAULT 0);
CREATE TABLE outbox(id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, draft TEXT NOT NULL, raw BLOB NOT NULL, message_id TEXT NOT NULL, recipients TEXT NOT NULL, send_at INTEGER NOT NULL, sending INTEGER NOT NULL DEFAULT 0, error TEXT);
CREATE TABLE drafts(id INTEGER PRIMARY KEY, account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, draft TEXT NOT NULL, changed INTEGER NOT NULL);
CREATE TABLE senders(email TEXT PRIMARY KEY COLLATE NOCASE, name TEXT NOT NULL DEFAULT '', category INTEGER, written INTEGER NOT NULL DEFAULT 0, seen INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
PRAGMA user_version = 1;
";

/// A mark on a message that is to be moved waits until it has come there, as
/// it is looked for where the list has it.
const FREE: &str = "(json_extract(op, '$.Flag.message') IS NULL OR json_extract(op, '$.Flag.message') NOT IN (SELECT json_extract(op, '$.Move.message') FROM ops WHERE json_extract(op, '$.Move.message') IS NOT NULL))";

/// `numbers`: SQLite gives the number of the last one that is gone to the next
/// that comes, and then what still points at the one points at the other.
/// What is asked for again and again is answered from the indexes alone: the
/// rows are long, and each page of them has to be decrypted.
const SECOND: &str = "
ALTER TABLE messages ADD COLUMN worded INTEGER NOT NULL DEFAULT 0;
UPDATE messages SET worded = 1 WHERE hash IN (SELECT hash FROM bodies);
ALTER TABLE messages ADD COLUMN back INTEGER NOT NULL DEFAULT 0;
ALTER TABLE accounts ADD COLUMN aliases TEXT NOT NULL DEFAULT '';
ALTER TABLE senders ADD COLUMN blocked INTEGER NOT NULL DEFAULT 0;
CREATE TABLE muted(account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, thread INTEGER NOT NULL, PRIMARY KEY(account, thread)) WITHOUT ROWID;
CREATE TABLE awaits(account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, message_id TEXT NOT NULL, at INTEGER NOT NULL, subject TEXT, PRIMARY KEY(account, message_id)) WITHOUT ROWID;
CREATE TABLE templates(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, body TEXT NOT NULL);
CREATE TABLE rules(account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, email TEXT NOT NULL COLLATE NOCASE, folder INTEGER NOT NULL REFERENCES folders ON DELETE CASCADE, since INTEGER NOT NULL, PRIMARY KEY(account, email)) WITHOUT ROWID;
CREATE TABLE sorted(account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE, hash TEXT NOT NULL, PRIMARY KEY(account, hash)) WITHOUT ROWID;
CREATE TABLE replies(uid TEXT PRIMARY KEY, answer INTEGER NOT NULL) WITHOUT ROWID;
ALTER TABLE ops ADD COLUMN begun INTEGER NOT NULL DEFAULT 0;
ALTER TABLE outbox ADD COLUMN tries INTEGER NOT NULL DEFAULT 0;
CREATE TABLE numbers(last INTEGER NOT NULL);
INSERT INTO numbers SELECT 1 + MAX((SELECT COALESCE(MAX(id), 0) FROM messages), (SELECT COALESCE(MAX(thread), 0) FROM refs), (SELECT COALESCE(MAX(id), 0) FROM ops), (SELECT COALESCE(MAX(id), 0) FROM outbox), (SELECT COALESCE(MAX(id), 0) FROM drafts));
DROP INDEX by_folder;
CREATE INDEX listed ON messages(folder, thread, sort, seen, starred, files, snoozed, from_email, category, account);
CREATE INDEX unread ON messages(folder, thread, from_email, category) WHERE seen = 0 AND snoozed IS NULL;
CREATE INDEX stars ON messages(thread) WHERE starred = 1;
CREATE INDEX asleep ON messages(snoozed) WHERE snoozed IS NOT NULL;
CREATE INDEX back ON messages(thread) WHERE back = 1;
CREATE INDEX wordless ON messages(account, date) WHERE worded = 0;
PRAGMA user_version = 2;
";

/// `due`: when a draft goes to the server, if it is not there as it is.
/// `trying`: the id that it was last on its way there with. `there`: it has
/// been seen among the drafts of the server. `papers`: the words in the files
/// of messages, empty when there are none that can be read. `unnamed`: messages that came
/// before the names of their files were written down.
const THIRD: &str = "
ALTER TABLE drafts ADD COLUMN due INTEGER;
ALTER TABLE drafts ADD COLUMN trying TEXT NOT NULL DEFAULT '';
ALTER TABLE drafts ADD COLUMN there INTEGER NOT NULL DEFAULT 0;
ALTER TABLE drafts ADD COLUMN looked TEXT NOT NULL DEFAULT '';
ALTER TABLE senders ADD COLUMN dear INTEGER NOT NULL DEFAULT 0;
ALTER TABLE senders ADD COLUMN only_last INTEGER NOT NULL DEFAULT 0;
CREATE TABLE searches(id INTEGER PRIMARY KEY, name TEXT NOT NULL, query TEXT NOT NULL UNIQUE);
CREATE TABLE groups(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, members TEXT NOT NULL);
CREATE TABLE attachments(hash TEXT NOT NULL, place INTEGER NOT NULL, name TEXT NOT NULL, mime TEXT NOT NULL, size INTEGER NOT NULL, PRIMARY KEY(hash, place)) WITHOUT ROWID;
CREATE TABLE unnamed AS SELECT DISTINCT hash FROM messages WHERE files = 1 AND worded = 1;
CREATE INDEX filed ON messages(date) WHERE files = 1;
DROP INDEX listed;
CREATE INDEX by_time ON messages(sort DESC, thread DESC, folder, seen, starred, files, snoozed, from_email, category, account, date);
CREATE TRIGGER forget AFTER DELETE ON bodies BEGIN DELETE FROM attachments WHERE hash = old.hash; END;
CREATE TABLE papers(hash TEXT PRIMARY KEY, words TEXT NOT NULL) WITHOUT ROWID;
CREATE TRIGGER forget_papers AFTER DELETE ON bodies BEGIN DELETE FROM papers WHERE hash = old.hash; END;
PRAGMA user_version = 3;
";

/// For those who have tried what came between 0.2 and 0.3: each is done if it
/// is not already.
const FOURTH: [&str; 16] = [
    "ALTER TABLE drafts ADD COLUMN due INTEGER",
    "ALTER TABLE drafts ADD COLUMN trying TEXT NOT NULL DEFAULT ''",
    "ALTER TABLE drafts ADD COLUMN there INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE drafts ADD COLUMN looked TEXT NOT NULL DEFAULT ''",
    "ALTER TABLE senders ADD COLUMN dear INTEGER NOT NULL DEFAULT 0",
    "ALTER TABLE senders ADD COLUMN only_last INTEGER NOT NULL DEFAULT 0",
    "CREATE TABLE searches(id INTEGER PRIMARY KEY, name TEXT NOT NULL, query TEXT NOT NULL UNIQUE)",
    "CREATE TABLE groups(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, members TEXT NOT NULL)",
    "CREATE TABLE attachments(hash TEXT NOT NULL, place INTEGER NOT NULL, name TEXT NOT NULL, mime TEXT NOT NULL, size INTEGER NOT NULL, PRIMARY KEY(hash, place)) WITHOUT ROWID",
    "CREATE TABLE unnamed AS SELECT DISTINCT hash FROM messages WHERE files = 1 AND worded = 1",
    "CREATE INDEX filed ON messages(date) WHERE files = 1",
    "DROP INDEX IF EXISTS listed",
    "CREATE INDEX by_time ON messages(sort DESC, thread DESC, folder, seen, starred, files, snoozed, from_email, category, account, date)",
    "CREATE TRIGGER forget AFTER DELETE ON bodies BEGIN DELETE FROM attachments WHERE hash = old.hash; END",
    "CREATE TABLE papers(hash TEXT PRIMARY KEY, words TEXT NOT NULL) WITHOUT ROWID",
    "CREATE TRIGGER forget_papers AFTER DELETE ON bodies BEGIN DELETE FROM papers WHERE hash = old.hash; END",
];

/// Bytes of words from the files of one message.
const MOST_FROM_FILES: usize = 100_000;

/// Seals and invitations, that are not files to the one who reads.
const NO_FILES: [&str; 5] = [
    "application/pkcs7-signature",
    "application/x-pkcs7-signature",
    "application/pgp-signature",
    "application/pgp-encrypted",
    "text/calendar",
];

/// Words that belong to no message any more.
/// Drafts have files from messages, that are to be found also when the server
/// has no such message any more.
const ORPHANS: &str = "DELETE FROM bodies WHERE hash NOT IN (SELECT hash FROM messages UNION SELECT COALESCE(json_extract(draft, '$.source'), '') FROM drafts UNION SELECT COALESCE(json_extract(draft, '$.source'), '') FROM outbox)";

/// A draft that is being written goes to the server after so many seconds
/// without a change.
const QUIET: i64 = 180;
/// And one that did not come through is tried again after so many.
const AGAIN: i64 = 900;
/// One that cannot go there, until it is changed.
const NEVER: i64 = i64::MAX;

/// So far back the newsletters are counted.
const HALF_A_YEAR: i64 = 183 * 86_400;

/// What is waiting for the user to log in again, to go the other way.
pub const NO_SMTP: &str = "no-smtp";

/// The kind of a message `m`, as the user has taught it, with `s` its sender.
const KIND: &str = "CASE WHEN s.dear = 1 THEN 0 ELSE COALESCE(s.category, CASE WHEN s.written > 0 THEN 0 ELSE m.category END) END";
/// A copy that is still in the archive, until the server has taken it away.
const NOT_THROWN: &str = "NOT EXISTS(SELECT 1 FROM messages t JOIN folders g ON g.id = t.folder WHERE t.hash = m.hash AND t.account = m.account AND g.role IN (3, 4))";

const MESSAGE: &str = "SELECT m.id, m.account, m.folder, f.role, m.uid, m.thread, m.head, m.seen, m.starred, m.answered, m.size, m.snoozed FROM messages m JOIN folders f ON f.id = m.folder";

fn message(r: &SqlRow) -> rusqlite::Result<Message> {
    let head: String = r.get(6)?;
    Ok(Message {
        id: r.get(0)?,
        account: r.get(1)?,
        folder: r.get(2)?,
        role: Role::from_number(r.get(3)?),
        uid: r.get(4)?,
        thread: r.get(5)?,
        head: serde_json::from_str(&head).unwrap_or_default(),
        flags: Flags { seen: r.get(7)?, starred: r.get(8)?, answered: r.get(9)? },
        size: r.get::<_, i64>(10)?.unsigned_abs(),
        snoozed: r.get(11)?,
    })
}

/// One that nothing has had before.
fn number(c: &Connection) -> R<i64> {
    c.query_row("UPDATE numbers SET last = last + 1 RETURNING last", [], |r| r.get(0)).map_err(e)
}

pub fn no_smtp() -> &'static str {
    tr(
        "Microsoft har stängt av den vanliga vägen att skicka för kontot. Logga in på kontot igen, så skickar Kuvert på ett annat sätt.",
        "Microsoft has turned off the usual way to send for this account. Log in to the account again, and Kuvert sends in another way.",
    )
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

impl Store {
    /// Opens the file, or makes it. When it cannot be opened with the key it
    /// is put aside, and true comes back: the mail is still on the server.
    pub fn open(path: &Path, key: &str) -> R<(Self, Opened)> {
        if let Some(d) = path.parent() {
            crate::config::private_dir(d).map_err(|e| e.to_string())?;
        }
        mend::settle(path)?;
        let opened = if !path.exists() || Self::fits(path, key) {
            let s = if mend::is_marked(path) { None } else { Some(Self::connect(path, key)) };
            match s {
                Some(Ok(s)) if s.can_begin() => (s, Opened::Whole),
                Some(Err(e)) if !mend::was_heard() => return Err(e),
                _ => (mend::mend(path, key)?, Opened::Mended),
            }
        } else {
            let aside = path.with_extension(format!("locked-{}", when::now()));
            std::fs::rename(path, aside).map_err(|e| e.to_string())?;
            for end in ["-wal", "-shm"] {
                let mut p = path.as_os_str().to_owned();
                p.push(end);
                let _ = std::fs::remove_file(p);
            }
            mend::clear_mark(path);
            (Self::connect(path, key)?, Opened::Locked)
        };
        mend::watch(path);
        Ok(opened)
    }

    /// What is shown first is read once, so that a damage there is mended at
    /// once. It takes no more time, as it is at hand when it is asked for.
    fn can_begin(&self) -> bool {
        mend::was_heard();
        let _ = (self.accounts(), self.folders(), self.drafts(), self.list(&Filter::new(View::Role(Role::Inbox))));
        !mend::was_heard()
    }

    fn unlock(path: &Path, key: &str) -> rusqlite::Result<Connection> {
        let c = Connection::open(path)?;
        // The program that was there before may not be quite done with it
        c.busy_timeout(std::time::Duration::from_secs(5))?;
        // 64 hexadecimal digits: the key itself, not a password to make one from
        debug_assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
        c.execute_batch(&format!("PRAGMA key = \"x'{key}'\";"))?;
        c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))?;
        Ok(c)
    }

    /// Whether the failure is something else than the key.
    fn fits(path: &Path, key: &str) -> bool {
        !matches!(Self::unlock(path, key), Err(rusqlite::Error::SqliteFailure(f, _)) if f.code == rusqlite::ErrorCode::NotADatabase)
    }

    fn connect(path: &Path, key: &str) -> R<Self> {
        let c = Self::unlock(path, key).map_err(e)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        let store = Self::prepare(c)?;
        let read = Self::unlock(path, key).map_err(e)?;
        read.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        read.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA cache_size = -32000; PRAGMA query_only = ON;").map_err(e)?;
        Ok(Self { read: Arc::new(Mutex::new(read)), ..store })
    }

    fn prepare(c: Connection) -> R<Self> {
        c.busy_timeout(std::time::Duration::from_secs(5)).map_err(e)?;
        c.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16000;")
            .map_err(e)?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(e)?;
        match version {
            0 => c.execute_batch(&format!("BEGIN; {TABLES} {SECOND} {THIRD} COMMIT;")).map_err(e)?,
            1 => c.execute_batch(&format!("BEGIN; {SECOND} {THIRD} COMMIT;")).map_err(e)?,
            2 => c.execute_batch(&format!("BEGIN; {THIRD} COMMIT;")).map_err(e)?,
            3..=5 => {}
            _ => return Err(tr("Mejlen är sparad av en nyare Kuvert.", "The mail was saved by a newer Kuvert.").into()),
        }
        if version < 5 {
            for s in FOURTH {
                match c.execute_batch(s) {
                    Err(x) if !x.to_string().contains("duplicate column") && !x.to_string().contains("already exists") => return Err(e(x)),
                    _ => {}
                }
            }
            c.execute_batch("PRAGMA user_version = 5").map_err(e)?;
        }
        c.execute("UPDATE ops SET begun = 0", []).map_err(e)?;
        // One that was being sent when the program ended may or may not have
        // gone: the user has to say, rather than it being sent twice
        c.execute(
            "UPDATE outbox SET sending = 0, error = ?1 WHERE sending = 1",
            [tr(
                "Kuvert stängdes medan mejlet skickades. Titta i Skickat innan du försöker igen.",
                "Kuvert ended while this was being sent. Look in Sent before you try again.",
            )],
        )
        .map_err(e)?;
        let c = Arc::new(Mutex::new(c));
        Ok(Self { read: c.clone(), write: c })
    }

    /// Only in memory: for the tests and the demo.
    pub fn memory() -> R<Self> {
        Self::prepare(Connection::open_in_memory().map_err(e)?)
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.write.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// To look with.
    fn r(&self) -> MutexGuard<'_, Connection> {
        self.read.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // ── Accounts and folders ────────────────────────────────────────────

    pub fn accounts(&self) -> R<Vec<Account>> {
        let c = self.r();
        let mut q = c.prepare("SELECT id, provider, email, name, color, signature, aliases FROM accounts ORDER BY id").map_err(e)?;
        let v = q.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                provider: Provider::from_word(&r.get::<_, String>(1)?).unwrap_or(Provider::Google),
                email: r.get(2)?,
                name: r.get(3)?,
                color: usize::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                signature: r.get(5)?,
                aliases: r.get(6)?,
            })
        });
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Adds one, or finds the one that is there already.
    pub fn add_account(&self, provider: Provider, email: &str, name: &str) -> R<i64> {
        let c = self.c();
        if let Some(id) = c.query_row("SELECT id FROM accounts WHERE email = ?1", [email], |r| r.get(0)).optional().map_err(e)? {
            return Ok(id);
        }
        c.execute(
            "INSERT INTO accounts(provider, email, name, color) VALUES(?1, ?2, ?3, (SELECT count(*) FROM accounts))",
            params![provider.word(), email, name],
        )
        .map_err(e)?;
        let id = c.last_insert_rowid();
        // Those that were saved when the account was not
        c.execute("UPDATE drafts SET account = ?1 WHERE account NOT IN (SELECT id FROM accounts)", [id]).map_err(e)?;
        Ok(id)
    }

    pub fn change_account(&self, a: &Account) -> R<()> {
        self.c()
            .execute(
                "UPDATE accounts SET name = ?2, color = ?3, signature = ?4, aliases = ?5 WHERE id = ?1",
                params![a.id, a.name, a.color as i64, a.signature, a.others().join(", ")],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn remove_account(&self, id: i64) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        t.execute("DELETE FROM words WHERE rowid IN (SELECT id FROM messages WHERE account = ?1)", [id]).map_err(e)?;
        t.execute("DELETE FROM accounts WHERE id = ?1", [id]).map_err(e)?;
        t.execute(ORPHANS, []).map_err(e)?;
        // Those that only this account knew
        t.execute("DELETE FROM senders WHERE NOT EXISTS(SELECT 1 FROM accounts) OR (written = 0 AND blocked = 0 AND dear = 0 AND only_last = 0 AND email NOT IN (SELECT from_email FROM messages))", [])
            .map_err(e)?;
        t.commit().map_err(e)?;
        if let Some(p) = c.path() {
            mend::forget(Path::new(p));
        }
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;").map_err(e)
    }

    pub fn folders(&self) -> R<Vec<Folder>> {
        let c = self.r();
        let mut q = c
            .prepare(
                "SELECT f.id, f.account, f.name, f.title, f.role, (SELECT count(*) FROM messages m INDEXED BY unread WHERE m.folder = f.id AND m.seen = 0 AND m.snoozed IS NULL) FROM folders f ORDER BY f.account, f.role, f.title COLLATE NOCASE",
            )
            .map_err(e)?;
        let v = q.query_map([], |r| {
            Ok(Folder {
                id: r.get(0)?,
                account: r.get(1)?,
                name: r.get(2)?,
                title: r.get(3)?,
                role: Role::from_number(r.get(4)?),
                unread: usize::try_from(r.get::<_, i64>(5)?).unwrap_or(0),
            })
        });
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Those that the server has now: (name, title, role).
    pub fn set_folders(&self, account: i64, now: &[(String, String, Role)]) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        for (name, title, role) in now {
            t.execute(
                "INSERT INTO folders(account, name, title, role) VALUES(?1, ?2, ?3, ?4) ON CONFLICT(account, name) DO UPDATE SET title = excluded.title, role = excluded.role",
                params![account, name, title, *role as i64],
            )
            .map_err(e)?;
        }
        let args = std::iter::once(Value::from(account)).chain(now.iter().map(|(n, ..)| Value::from(n.clone())));
        let gone = format!("account = ? AND name NOT IN ({})", marks(now.len()));
        let args: Vec<Value> = args.collect();
        t.execute(
            &format!("DELETE FROM words WHERE rowid IN (SELECT id FROM messages WHERE folder IN (SELECT id FROM folders WHERE {gone}))"),
            params_from_iter(&args),
        )
        .map_err(e)?;
        if t.execute(&format!("DELETE FROM folders WHERE {gone}"), params_from_iter(&args)).map_err(e)? > 0 {
            t.execute(ORPHANS, []).map_err(e)?;
        }
        t.commit().map_err(e)
    }

    pub fn folder_of(&self, account: i64, role: Role) -> R<Option<i64>> {
        self.r()
            .query_row("SELECT id FROM folders WHERE account = ?1 AND role = ?2 ORDER BY id LIMIT 1", params![account, role as i64], |r| {
                r.get(0)
            })
            .optional()
            .map_err(e)
    }

    /// When the server has begun to count again, what is known of the folder
    /// is worth nothing. Returns true then.
    pub fn validity(&self, folder: i64, validity: u32) -> R<bool> {
        let mut c = self.c();
        let old: i64 = c.query_row("SELECT validity FROM folders WHERE id = ?1", [folder], |r| r.get(0)).map_err(e)?;
        if old == i64::from(validity) {
            return Ok(false);
        }
        let t = c.transaction().map_err(e)?;
        if old != 0 {
            t.execute("DELETE FROM words WHERE rowid IN (SELECT id FROM messages WHERE folder = ?1)", [folder]).map_err(e)?;
            t.execute("DELETE FROM messages WHERE folder = ?1", [folder]).map_err(e)?;
            t.execute(ORPHANS, []).map_err(e)?;
        }
        t.execute("UPDATE folders SET validity = ?2, floor = 0 WHERE id = ?1", params![folder, validity]).map_err(e)?;
        t.commit().map_err(e)?;
        Ok(old != 0)
    }

    pub fn answered(&self, m: &Message) -> R<bool> {
        answered(&self.r(), m.thread, &m.head)
    }

    /// The files of a message that has been fetched, but for those in its text.
    pub fn files_with(&self, message: i64) -> R<Vec<Attachment>> {
        let c = self.r();
        let mut q = c
            .prepare(
                "SELECT place, name, mime, size FROM attachments WHERE hash = (SELECT hash FROM messages WHERE id = ?1) ORDER BY place",
            )
            .map_err(e)?;
        let v = q.query_map([message], |r| {
            Ok(Attachment {
                index: usize::try_from(r.get::<_, i64>(0)?).unwrap_or_default(),
                name: r.get(1)?,
                mime: r.get(2)?,
                size: r.get::<_, i64>(3)?.unsigned_abs(),
                inline: false,
            })
        });
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// From this number and up, all that is in the folder is known. Below it
    /// only what has been searched for. 0: nothing has been fetched yet.
    pub fn floor(&self, folder: i64) -> R<u32> {
        self.r().query_row("SELECT floor FROM folders WHERE id = ?1", [folder], |r| r.get(0)).map_err(e)
    }

    pub fn set_floor(&self, folder: i64, floor: u32) -> R<()> {
        self.c().execute("UPDATE folders SET floor = ?2 WHERE id = ?1", params![folder, floor]).map_err(e)?;
        Ok(())
    }

    pub fn folder(&self, id: i64) -> R<Option<(String, Role)>> {
        self.r()
            .query_row("SELECT name, role FROM folders WHERE id = ?1", [id], |r| Ok((r.get(0)?, Role::from_number(r.get(1)?))))
            .optional()
            .map_err(e)
    }

    // ── From the server ─────────────────────────────────────────────────

    pub fn uids(&self, folder: i64) -> R<Vec<(u32, Flags)>> {
        let c = self.r();
        let mut q =
            c.prepare("SELECT uid, seen, starred, answered FROM messages WHERE folder = ?1 AND uid IS NOT NULL ORDER BY uid").map_err(e)?;
        let v = q.query_map([folder], |r| Ok((r.get(0)?, Flags { seen: r.get(1)?, starred: r.get(2)?, answered: r.get(3)? })));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// Those that are still there on the server, but on their way out: here
    /// they are gone already.
    pub fn leaving(&self, folder: i64) -> R<HashSet<u32>> {
        leaving(&self.c(), folder)
    }

    /// Those that have come. Returns the ones that are really new.
    pub fn arrived(&self, folder: i64, all: &[Arrived]) -> R<Vec<i64>> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let leaving = leaving(&t, folder)?;
        let (account, role): (i64, i64) =
            t.query_row("SELECT account, role FROM folders WHERE id = ?1", [folder], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        let role = Role::from_number(role);
        let mut new = vec![];
        let (mut away, mut sorted, mut last) = (vec![], vec![], HashSet::new());
        for a in all.iter().filter(|a| !leaving.contains(&a.uid)) {
            // The first lines have the server's own marks in them, so nobody
            // can make another message that is taken for this one
            let mut h = Sha256::new();
            h.update(&a.header);
            h.update(a.size.to_le_bytes());
            let hash = secrets::hex(&h.finalize()[..16]);
            // One that was moved here and has now got its number
            let moved: Option<i64> = t
                .query_row("SELECT id FROM messages WHERE folder = ?1 AND uid IS NULL AND hash = ?2", params![folder, hash], |r| r.get(0))
                .optional()
                .map_err(e)?;
            if let Some(id) = moved {
                t.execute("UPDATE OR REPLACE messages SET uid = ?2 WHERE id = ?1", params![id, a.uid]).map_err(e)?;
                continue;
            }
            let mut head = message::head(&a.header);
            if head.date <= 0 || head.date > when::now() + 86_400 {
                head.date = a.received;
            }
            let thread = thread_for(&t, account, &head)?;
            // The words may be known from another folder
            let old: Option<(String, bool)> = t
                .query_row(
                    "SELECT preview, files FROM messages WHERE hash = ?1 AND EXISTS(SELECT 1 FROM bodies b WHERE b.hash = ?1) LIMIT 1",
                    [&hash],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(e)?;
            let first = t.query_row("SELECT count(*) FROM messages WHERE hash = ?1", [&hash], |r| r.get::<_, i64>(0)).map_err(e)? == 0;
            // All the mail at Gmail may have been looked through just before
            let only_archived = role == Role::Inbox
                && t.query_row(
                    "SELECT count(*) FROM messages m JOIN folders f ON f.id = m.folder WHERE m.hash = ?1 AND f.role != 2",
                    [&hash],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(e)?
                    == 0;
            let (preview, files) = old.clone().unwrap_or((String::new(), head.attachments));
            let id = number(&t)?;
            let added = t
                .execute(
                    "INSERT OR IGNORE INTO messages(id, account, folder, uid, hash, thread, date, sort, seen, starred, answered, from_email, category, head, preview, files, size, worded) VALUES(?17, ?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                    params![account, folder, a.uid, hash, thread, head.date, a.flags.seen, a.flags.starred, a.flags.answered, head.from.email.to_lowercase(), head.category.number(), json(&head), preview, files, a.size as i64, old.is_some(), id],
                )
                .map_err(e)?;
            if added == 0 {
                continue;
            }
            if thread == 0 {
                t.execute("UPDATE messages SET thread = ?1 WHERE id = ?1", [id]).map_err(e)?;
            }
            let thread = if thread == 0 { id } else { thread };
            for r in head.refs.iter().chain([&head.message_id]).filter(|r| !r.is_empty()) {
                t.execute("INSERT OR REPLACE INTO refs(account, message_id, thread) VALUES(?1, ?2, ?3)", params![account, r, thread])
                    .map_err(e)?;
            }
            let raw: Option<Vec<u8>> = if old.is_some() {
                t.query_row("SELECT raw FROM bodies WHERE hash = ?1", [&hash], |r| r.get(0)).optional().map_err(e)?
            } else {
                None
            };
            let words = raw.map_or(Ok(String::new()), |r| words_of(&t, &hash, &message::body(&r)))?;
            index(&t, id, &head, &words)?;
            if role == Role::Sent {
                let at: Option<i64> = t
                    .query_row(
                        "DELETE FROM awaits WHERE account = ?1 AND message_id = COALESCE((SELECT message_id FROM awaits WHERE account = ?1 AND message_id = ?2), (SELECT message_id FROM awaits WHERE account = ?1 AND subject = ?3 AND ?4 > ?5 ORDER BY at LIMIT 1)) RETURNING at",
                        // By what it is about, only when it has just been sent
                        params![account, head.message_id, head.subject, head.date, when::now() - 3600],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(e)?;
                // It may have been answered before the copy of it came
                if at.is_some() && !answered(&t, thread, &head)? {
                    t.execute("UPDATE messages SET snoozed = ?2 WHERE id = ?1", params![id, at]).map_err(e)?;
                }
            } else if role != Role::Drafts && !head.auto {
                // An answer: there is nothing more to wait for
                t.execute(
                    "UPDATE messages SET snoozed = NULL, back = 0 WHERE thread = ?1 AND date < ?2 AND (snoozed IS NOT NULL OR back = 1) AND from_email != ?3 AND folder IN (SELECT id FROM folders WHERE role = 1)",
                    params![thread, head.date, head.from.email.to_lowercase()],
                )
                .map_err(e)?;
            }
            if role == Role::Inbox {
                let is = |sql: &str, args: &[&dyn rusqlite::ToSql]| {
                    t.query_row(sql, args, |_| Ok(())).optional().map(|r| r.is_some()).map_err(e)
                };
                // Only what is new: older mail may have been put here by the
                // user, and a borrowed address gets no place of honour
                let sql = "SELECT folder FROM rules WHERE account = ?1 AND email = ?2 AND since <= ?3";
                let ruled: Option<i64> = t
                    .query_row(sql, params![account, head.from.email, a.received.max(head.date)], |r| r.get(0))
                    .optional()
                    .map_err(e)?
                    .filter(|_| (first || only_archived) && head.auth != message::Auth::Fail);
                if is("SELECT 1 FROM senders WHERE email = ?1 AND blocked = 1", &[&head.from.email])? {
                    away.push((id, Role::Junk));
                } else if let Some(to) = ruled
                    // Once: whoever puts it back in the inbox wants it there
                    && t.execute("INSERT OR IGNORE INTO sorted(account, hash) VALUES(?1, ?2)", params![account, hash]).map_err(e)? == 1
                {
                    sorted.push((id, to));
                } else if is("SELECT 1 FROM muted WHERE account = ?1 AND thread = ?2", &[&account, &thread])? {
                    away.push((id, Role::Archive));
                } else if (first || only_archived)
                    && head.category == Category::News
                    && head.auth != message::Auth::Fail
                    && is("SELECT 1 FROM senders WHERE email = ?1 AND only_last = 1", &[&head.from.email])?
                    // Once here too
                    && t.execute("INSERT OR IGNORE INTO sorted(account, hash) VALUES(?1, 'last ' || ?2)", params![account, hash]).map_err(e)?
                        == 1
                {
                    last.insert(head.from.email.clone());
                }
            }
            if first {
                count_people(&t, role, &head)?;
            }
            if first || only_archived {
                new.push(id);
            }
        }
        t.commit().map_err(e)?;
        drop(c);
        for (id, to) in sorted {
            let _ = self.move_to_folder(&[id], to, 0);
            new.retain(|n| *n != id);
        }
        for email in last {
            let gone = self.throw_older(account, &email, 0).unwrap_or_default();
            new.retain(|n| !gone.iter().any(|(_, op)| matches!(op, Op::Move { message, .. } if message == n)));
        }
        for (id, to) in away {
            // Without such a folder it stays, but is not told of
            let _ = self.move_to(&[id], to, 0);
            new.retain(|n| *n != id);
        }
        Ok(new)
    }

    /// The marks on the server, except for those that wait to be changed.
    pub fn flags_now(&self, folder: i64, now: &[(u32, Flags)]) -> R<usize> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let mut n = 0;
        for (uid, f) in now {
            n += t
                .execute(
                    "UPDATE messages SET seen = ?3, starred = ?4, answered = ?5 WHERE folder = ?1 AND uid = ?2 AND NOT (seen = ?3 AND starred = ?4 AND answered = ?5) AND id NOT IN (SELECT json_extract(op, '$.Flag.message') FROM ops WHERE json_extract(op, '$.Flag.message') IS NOT NULL)",
                    params![folder, uid, f.seen, f.starred, f.answered],
                )
                .map_err(e)?;
        }
        t.commit().map_err(e)?;
        Ok(n)
    }

    pub fn gone(&self, folder: i64, uids: &[u32]) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        for uid in uids {
            if let Some(id) = t
                .query_row("SELECT id FROM messages WHERE folder = ?1 AND uid = ?2", params![folder, uid], |r| r.get(0))
                .optional()
                .map_err(e)?
            {
                drop_message(&t, id)?;
            }
        }
        t.commit().map_err(e)
    }

    /// Those that were moved here, and have not been found among those that the
    /// server has: (message, its id). At Gmail one that is archived is there
    /// already, and gets no new number.
    pub fn unsettled(&self, folder: i64) -> R<Vec<(i64, String)>> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let waits = "id NOT IN (SELECT json_extract(op, '$.Move.message') FROM ops WHERE json_extract(op, '$.Move.message') IS NOT NULL)";
        let v: Vec<(i64, String, bool)> = {
            let mut q = t
                .prepare(&format!(
                    "SELECT m.id, COALESCE(json_extract(m.head, '$.message_id'), ''), EXISTS(SELECT 1 FROM messages o WHERE o.folder = m.folder AND o.hash = m.hash AND o.uid IS NOT NULL) FROM messages m WHERE m.folder = ?1 AND m.uid IS NULL AND m.{waits}"
                ))
                .map_err(e)?;
            let v = q.query_map([folder], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(e)?;
            v.collect::<Result<_, _>>().map_err(e)?
        };
        for (id, ..) in v.iter().filter(|(.., twin)| *twin) {
            drop_message(&t, *id)?;
        }
        t.commit().map_err(e)?;
        Ok(v.into_iter().filter(|(.., twin)| !twin).map(|(id, m, _)| (id, m)).collect())
    }

    /// The number of one of them, or none when it is not there.
    pub fn settle(&self, message: i64, uid: Option<u32>) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let taken = |uid: u32| {
            t.query_row(
                "SELECT 1 FROM messages WHERE uid = ?2 AND folder = (SELECT folder FROM messages WHERE id = ?1)",
                params![message, uid],
                |_| Ok(()),
            )
            .optional()
            .map_err(e)
        };
        match uid {
            Some(u) if taken(u)?.is_none() => {
                t.execute("UPDATE messages SET uid = ?2 WHERE id = ?1 AND uid IS NULL", params![message, u]).map_err(e)?;
            }
            _ => drop_message(&t, message)?,
        }
        t.commit().map_err(e)
    }

    /// Those without words yet, the newest first: (message, folder, uid, size).
    pub fn wordless(&self, account: i64, largest: u64, limit: usize) -> R<Vec<(i64, i64, u32, u64)>> {
        let c = self.r();
        let mut q = c
            .prepare(
                "SELECT m.id, m.folder, m.uid, m.size FROM messages m JOIN folders f ON f.id = m.folder WHERE m.account = ?1 AND m.uid IS NOT NULL AND m.size <= ?2 AND f.role NOT IN (3, 4) AND m.worded = 0 GROUP BY m.hash ORDER BY m.date DESC LIMIT ?3",
            )
            .map_err(e)?;
        let v = q.query_map(params![account, largest as i64, limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?.unsigned_abs()))
        });
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// All of a message has come.
    pub fn set_body(&self, message: i64, raw: &[u8]) -> R<()> {
        // Read before the file is locked: it takes some time
        let mut body = message::body(raw);
        if body.broken {
            // What is said instead is not in it
            body.page = Default::default();
        }
        let mut preview = message::preview(&body.page);
        if preview.is_empty() {
            // Then the files are what it is about
            let names: Vec<&str> = body.attachments.iter().filter(|a| !a.inline).map(|a| a.name.as_str()).take(5).collect();
            preview = names.join(", ");
        }
        let files = body.attachments.iter().any(|a| !a.inline);
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let Some(hash) =
            t.query_row("SELECT hash FROM messages WHERE id = ?1", [message], |r| r.get::<_, String>(0)).optional().map_err(e)?
        else {
            return Ok(());
        };
        t.execute("INSERT OR REPLACE INTO bodies(hash, raw) VALUES(?1, ?2)", params![hash, raw]).map_err(e)?;
        t.execute("UPDATE messages SET preview = ?2, files = ?3, worded = 1 WHERE hash = ?1", params![hash, preview, files]).map_err(e)?;
        keep_names(&t, &hash, &body.attachments)?;
        index_all(&t, &hash, &body)?;
        t.commit().map_err(e)
    }

    /// Reads the files of a message that nobody has read yet, so that what is
    /// in them can be searched for. False when there are none left.
    pub fn read_papers(&self, read: impl Fn(&[u8]) -> Result<String, String>) -> R<bool> {
        let next: Option<String> = self
            .r()
            .query_row("SELECT hash FROM attachments WHERE hash NOT IN (SELECT hash FROM papers) LIMIT 1", [], |r| r.get(0))
            .optional()
            .map_err(e)?;
        let Some(hash) = next else { return Ok(false) };
        let raw = self.body_named(&hash)?.unwrap_or_default();
        let body = message::body(&raw);
        let mut words = String::new();
        for a in body.attachments.iter().filter(|a| !a.inline && a.size <= paper::LARGEST && paper::readable(&a.name, &a.mime)).take(10) {
            if let Some(Ok(w)) = message::attachment(&raw, a.index).map(|f| read(&f)) {
                words.push_str(&w[..w.floor_char_boundary(MOST_FROM_FILES.saturating_sub(words.len()))]);
                words.push('\n');
            }
        }
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        t.execute("INSERT OR REPLACE INTO papers(hash, words) VALUES(?1, ?2)", params![hash, words.trim()]).map_err(e)?;
        if !words.trim().is_empty() {
            index_all(&t, &hash, &body)?;
        }
        t.commit().map_err(e)?;
        Ok(true)
    }

    /// Writes down the files of some messages that came before that was done.
    /// False when there are none left.
    pub fn name_files(&self) -> R<bool> {
        let some: Vec<String> = {
            let c = self.r();
            let mut q = c.prepare("SELECT hash FROM unnamed LIMIT 20").map_err(e)?;
            q.query_map([], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)?
        };
        let mut all = vec![];
        for hash in &some {
            let raw = self.body_named(hash)?;
            all.push((hash, raw.map(|r| message::body(&r).attachments).unwrap_or_default()));
        }
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        for (hash, v) in all {
            keep_names(&t, hash, &v)?;
            t.execute("DELETE FROM unnamed WHERE hash = ?1", [hash]).map_err(e)?;
        }
        t.commit().map_err(e)?;
        Ok(!some.is_empty())
    }

    pub fn person(&self, a: &Address, most: usize) -> R<Person> {
        let email = a.email.to_lowercase();
        let (got, first) = self
            .r()
            .query_row(
                "SELECT count(DISTINCT hash), COALESCE(MIN(date), 0) FROM messages m JOIN folders f ON f.id = m.folder WHERE from_email = ?1 AND f.role NOT IN (3, 4)",
                [&email],
                |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)),
            )
            .map_err(e)?;
        let (name, written, blocked, dear) = self
            .r()
            .query_row("SELECT name, written > 0, blocked, dear FROM senders WHERE email = ?1", [&email], |r| {
                Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(e)?
            .unwrap_or_default();
        let name = if a.name.trim().is_empty() { name } else { a.name.clone() };
        let f = Filter { query: Query::parse(&format!("med:{email}")), limit: most * 4, ..Filter::new(View::Everywhere) };
        // One that only has the address as its name is somebody else
        let mut recent = vec![];
        for r in self.list(&f)? {
            let all = r.messages.iter().map(|id| self.message(*id)).collect::<R<Vec<_>>>()?;
            let with = |h: &Head| h.from.is(&email) || h.to.iter().chain(&h.cc).any(|a| a.is(&email));
            if recent.len() < most && all.iter().flatten().any(|m| with(&m.head)) {
                recent.push(r);
            }
        }
        let files = self.files_of(None, Sort::All, "", Some(&email), most)?.into_iter().filter(|f| f.file.is_some()).collect();
        Ok(Person {
            address: Address { name, email: a.email.clone() },
            got: usize::try_from(got).unwrap_or(0),
            first,
            written,
            blocked,
            dear,
            recent,
            files,
        })
    }

    /// The files in all the mail, the newest first. `words` are looked for in
    /// their names, and in who sent them.
    pub fn files(&self, account: Option<i64>, sort: Sort, words: &str, most: usize) -> R<Vec<Filed>> {
        self.files_of(account, sort, words, None, most)
    }

    /// `with`: only those from that address, and those sent to it.
    fn files_of(&self, account: Option<i64>, sort: Sort, words: &str, with: Option<&str>, most: usize) -> R<Vec<Filed>> {
        let c = self.r();
        let mut q = c
            .prepare(
                "SELECT m.id, m.thread, m.date, m.head, f.role, m.hash, a.place, a.name, a.mime, a.size FROM messages m JOIN folders f ON f.id = m.folder LEFT JOIN attachments a ON a.hash = m.hash WHERE m.files = 1 AND f.role NOT IN (3, 4, 5) AND (?1 IS NULL OR m.account = ?1) AND (?2 IS NULL OR m.from_email = ?2 OR f.role = 1) ORDER BY m.date DESC, m.hash, a.place",
            )
            .map_err(e)?;
        let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
        let (mut v, mut seen) = (vec![], HashSet::new());
        let mut rows = q.query(params![account, with]).map_err(e)?;
        while let Some(r) = rows.next().map_err(e)? {
            let place: Option<i64> = r.get(6).map_err(e)?;
            if !seen.insert((r.get::<_, String>(5).map_err(e)?, place)) {
                continue;
            }
            let file = match place {
                Some(n) => Some(Attachment {
                    index: usize::try_from(n).unwrap_or_default(),
                    name: r.get(7).map_err(e)?,
                    mime: r.get(8).map_err(e)?,
                    size: r.get::<_, i64>(9).map_err(e)?.unsigned_abs(),
                    inline: false,
                }),
                None => None,
            };
            if file.as_ref().is_some_and(|a| NO_FILES.contains(&a.mime.as_str()))
                || sort != Sort::All && file.as_ref().map(Sort::of) != Some(sort)
            {
                continue;
            }
            let head: Head = serde_json::from_str(&r.get::<_, String>(3).map_err(e)?).unwrap_or_default();
            let sent = r.get::<_, i64>(4).map_err(e)? == 1;
            let who = if sent { head.to.first().cloned().unwrap_or_default() } else { head.from.clone() };
            if with.is_some_and(|w| !who.is(w)) {
                continue;
            }
            if !words.is_empty() {
                let name = file.as_ref().map_or("", |a| a.name.as_str());
                let all = format!("{name} {} {} {}", who.name, who.email, head.subject).to_lowercase();
                if !words.iter().all(|w| all.contains(w)) {
                    continue;
                }
            }
            v.push(Filed {
                message: r.get(0).map_err(e)?,
                thread: r.get(1).map_err(e)?,
                date: r.get(2).map_err(e)?,
                who,
                sent,
                subject: head.title().to_string(),
                file,
            });
            if v.len() == most {
                break;
            }
        }
        Ok(v)
    }

    pub fn body(&self, message: i64) -> R<Option<Vec<u8>>> {
        self.r()
            .query_row("SELECT b.raw FROM bodies b JOIN messages m ON m.hash = b.hash WHERE m.id = ?1", [message], |r| r.get(0))
            .optional()
            .map_err(e)
    }

    /// By the store's own name for it.
    pub fn body_named(&self, hash: &str) -> R<Option<Vec<u8>>> {
        self.r().query_row("SELECT raw FROM bodies WHERE hash = ?1", [hash], |r| r.get(0)).optional().map_err(e)
    }

    pub fn name_of(&self, message: i64) -> R<String> {
        self.r().query_row("SELECT hash FROM messages WHERE id = ?1", [message], |r| r.get(0)).map_err(e)
    }

    // ── To look at ──────────────────────────────────────────────────────

    pub fn message(&self, id: i64) -> R<Option<Message>> {
        self.r().query_row(&format!("{MESSAGE} WHERE m.id = ?1"), [id], message).optional().map_err(e)
    }

    /// A whole conversation, the oldest first, each message once.
    pub fn thread(&self, thread: i64) -> R<Vec<Message>> {
        let c = self.r();
        // From the folder that says the most: the inbox before the archive
        let mut q = c
            .prepare(&format!("{MESSAGE} WHERE m.thread = ?1 GROUP BY m.hash HAVING f.role = MIN(f.role) ORDER BY m.date, m.id"))
            .map_err(e)?;
        let v: Vec<Message> = q.query_map([thread], message).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        // What is thrown away is not shown among the rest
        let kept: Vec<Message> = v.iter().filter(|m| !matches!(m.role, Role::Trash | Role::Junk | Role::Drafts)).cloned().collect();
        Ok(if kept.is_empty() { v } else { kept })
    }

    fn any_back(&self) -> R<bool> {
        self.r().query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE back = 1)", [], |r| r.get(0)).map_err(e)
    }

    pub fn list(&self, f: &Filter) -> R<Vec<Row>> {
        self.list_by(f, true)
    }

    /// `first`: finds out which conversations are the newest before anything
    /// is put together of them. It is the same list without that, but slow.
    fn list_by(&self, f: &Filter, first: bool) -> R<Vec<Row>> {
        let mut and = vec![];
        match f.view {
            // Asked for by its name, it is looked in whatever it is
            View::Everywhere if f.query.place.is_some() => and.push(format!("f.role = {}", f.query.place.unwrap_or(Role::Inbox) as i64)),
            // Asked for only when there are any: it costs the use of the index
            View::Role(Role::Inbox) if self.any_back()? => and.push("(f.role = 0 OR m.back = 1)".into()),
            View::Role(r) => and.push(format!("f.role = {}", r as i64)),
            View::Folder(id) => and.push(format!("m.folder = {id}")),
            View::Starred => and.push("m.starred = 1 AND f.role NOT IN (3, 4)".into()),
            View::Snoozed => and.push("m.snoozed IS NOT NULL".into()),
            View::Everywhere => and.push("f.role NOT IN (3, 4)".into()),
        }
        if f.view == View::Role(Role::Inbox) && f.query.is_empty() {
            and.push("m.snoozed IS NULL".into());
        }
        if let Some(a) = f.account {
            and.push(format!("m.account = {a}"));
        }
        if let Some(k) = f.category {
            and.push(format!("{KIND} = {}", k.number()));
        }
        let q = &f.query;
        if f.unread || q.unread == Some(true) {
            and.push("m.seen = 0".into());
        } else if q.unread == Some(false) {
            and.push("m.seen = 1".into());
        }
        if let Some(is) = q.files {
            and.push(format!("m.files = {}", i64::from(is)));
        }
        if let Some(is) = q.dear {
            and.push(format!("COALESCE(s.dear, 0) = {}", i32::from(is)));
        }
        if let Some(is) = q.starred {
            and.push(format!("m.starred = {}", i64::from(is)));
        }
        if let Some(n) = q.larger {
            and.push(format!("m.size >= {n}"));
        }
        if let Some(n) = q.smaller {
            and.push(format!("m.size < {n}"));
        }
        // Gmail has what is in the inbox among all the mail too
        and.extend(q.outside.iter().map(|r| {
            format!("NOT EXISTS(SELECT 1 FROM messages o JOIN folders g ON g.id = o.folder WHERE o.hash = m.hash AND o.account = m.account AND g.role = {})", *r as i64)
        }));
        if let Some(t) = q.after {
            and.push(format!("m.date >= {t}"));
        }
        if let Some(t) = q.before {
            and.push(format!("m.date < {t}"));
        }
        let c = self.r();
        // With a plus the ids are looked for among these, and not the other way:
        // there can be as many as there is mail.
        // Looked up once, though it is asked about more than once. The table is
        // in the memory, and is all that this connection ever writes
        let locked: bool = c.query_row("PRAGMA query_only", [], |r| r.get(0)).map_err(e)?;
        let look_up = |table: &str, words: String| -> R<()> {
            let fill = || {
                c.execute_batch(&format!(
                    "PRAGMA query_only = OFF; CREATE TEMP TABLE IF NOT EXISTS {table}(id INTEGER PRIMARY KEY); DELETE FROM temp.{table};"
                ))?;
                c.execute(&format!("INSERT INTO temp.{table} SELECT rowid FROM words WHERE words MATCH ?1"), [words])
            };
            let filled = fill().map_err(e);
            c.pragma_update(None, "query_only", locked).map_err(e)?;
            filled.map(|_| ())
        };
        if let Some(w) = q.fts() {
            look_up("hits", w)?;
            and.push("+m.id IN temp.hits".into());
        } else if !q.words.is_empty() {
            return Ok(vec![]);
        }
        if let Some(w) = q.fts_not() {
            look_up("misses", w)?;
            and.push("+m.id NOT IN temp.misses".into());
        }
        // An answer that is only begun does not make a conversation newer
        let newest =
            if f.view == View::Everywhere { "COALESCE(MAX(CASE WHEN f.role != 5 THEN m.sort END), MAX(m.sort))" } else { "MAX(m.sort)" };
        if first {
            let newest_first = |from: &str, more: &str| {
                format!(
                    "SELECT m.thread FROM {from} LEFT JOIN senders s ON s.email = m.from_email WHERE {} {more} ORDER BY m.sort DESC, m.thread DESC",
                    and.join(" AND ")
                )
            };
            let by_time = "messages m INDEXED BY by_time CROSS JOIN folders f ON f.id = m.folder";
            let mut threads: HashSet<i64> = HashSet::new();
            let mut take = |sql: &str, most: usize| -> R<()> {
                let mut q = c.prepare(sql).map_err(e)?;
                let mut rows = q.query([]).map_err(e)?;
                while threads.len() < most
                    && let Some(r) = rows.next().map_err(e)?
                {
                    threads.insert(r.get(0).map_err(e)?);
                }
                Ok(())
            };
            if f.view == View::Everywhere {
                take(&newest_first(by_time, "AND f.role != 5"), f.limit)?;
                // Where these belong is not known until the rest is
                take(&newest_first("folders f CROSS JOIN messages m ON m.folder = f.id", "AND f.role = 5"), usize::MAX)?;
            } else {
                take(&newest_first(by_time, ""), f.limit)?;
            }
            let all: Vec<String> = threads.iter().map(i64::to_string).collect();
            and.push(format!("m.thread IN ({})", all.join(",")));
        }
        let sql = format!(
            "SELECT m.thread, {newest}, group_concat(m.id), MIN(m.seen), MAX(m.starred), MAX(m.files), MIN({KIND}), MIN(m.snoozed), m.id, MAX(m.back AND f.role = 1), EXISTS(SELECT 1 FROM muted u WHERE u.account = m.account AND u.thread = m.thread) FROM messages m JOIN folders f ON f.id = m.folder LEFT JOIN senders s ON s.email = m.from_email WHERE {} GROUP BY m.thread ORDER BY {newest} DESC, m.thread DESC LIMIT {}",
            and.join(" AND "),
            f.limit
        );
        let mut q = c.prepare(&sql).map_err(e)?;
        let rows = q.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, bool>(9)?,
                r.get::<_, bool>(10)?,
            ))
        });
        let rows: Vec<_> = rows.map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        let mut of = c.prepare_cached("SELECT m.head, m.preview, m.account, m.answered, MIN(f.role), MAX(f.role = 1) FROM messages m JOIN folders f ON f.id = m.folder WHERE m.thread = ?1 AND (f.role NOT IN (3, 4, 5) OR m.id = ?2) GROUP BY m.hash ORDER BY m.date, m.id").map_err(e)?;
        let of_sent = f.view == View::Role(Role::Sent);
        let mut out = Vec::with_capacity(rows.len());
        for (thread, date, ids, seen, starred, files, kind, snoozed, newest, unanswered, muted) in rows {
            let all = of.query_map([thread, newest], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, bool>(3)?,
                    // At Gmail what is sent is among all the mail too. One to
                    // oneself is in the inbox, and is a letter there
                    match (r.get(4)?, r.get(5)?) {
                        (role, true) if role != 0 || of_sent => Role::Sent,
                        (role, _) => Role::from_number(role),
                    },
                ))
            });
            let all: Vec<(Head, String, i64, bool, Role)> = all
                .map_err(e)?
                .map(|r| r.map(|(h, p, a, w, r)| (serde_json::from_str(&h).unwrap_or_default(), p, a, w, r)))
                .collect::<Result<_, _>>()
                .map_err(e)?;
            // The one that was found, as it is in the conversation: from the
            // folder that says the most
            let hit = if f.query.is_empty() || all.len() < 2 {
                None
            } else {
                let sql = format!(
                    "SELECT m.id, m.date, MIN(f.role) FROM messages m JOIN folders f ON f.id = m.folder WHERE m.thread = ?1 AND m.hash = (SELECT hash FROM messages WHERE id IN ({ids}) ORDER BY sort DESC, id DESC LIMIT 1) GROUP BY m.hash"
                );
                let found: Option<(i64, i64)> = c.query_row(&sql, [thread], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(e)?;
                found.filter(|(_, date)| all.last().is_some_and(|l| l.0.date > *date)).map(|(id, _)| id)
            };
            // Among what is sent, it is about what the user wrote and to whom
            let own = all.iter().rev().find(|(.., r)| *r == Role::Sent).filter(|_| of_sent);
            let Some((head, preview, account, ..)) = own.or(all.last()) else { continue };
            // The face is that of the last one who wrote and is not the user
            let other = all.iter().rev().find(|(.., r)| *r != Role::Sent).unwrap_or(all.last().expect("not empty"));
            let sent = of_sent || other.4 == Role::Sent;
            let from = if sent { head.to.first().unwrap_or(&head.from).clone() } else { other.0.from.clone() };
            out.push(Row {
                thread,
                account: *account,
                messages: ids.split(',').filter_map(|i| i.parse().ok()).collect(),
                hit,
                date,
                people: if sent { to_whom(head) } else { taking_part(&all) },
                from,
                subject: all[0].0.title().to_string(),
                preview: preview.clone(),
                count: all.len(),
                unread: !seen,
                starred,
                files,
                answered: all.iter().any(|(_, _, _, w, r)| *w || *r == Role::Sent) && other.4 != Role::Sent,
                category: Category::from_number(kind),
                snoozed,
                unanswered,
                muted,
            });
        }
        Ok(out)
    }

    /// What several searches find: a few from each, the newest first, and each
    /// message once. Spam is never among them, even if it is asked for.
    pub fn found(&self, searches: &[Query], account: Option<i64>, most: usize) -> R<Vec<Message>> {
        let mut all = vec![];
        for q in searches.iter().filter(|q| !q.is_empty()) {
            let mut f = Filter::new(View::Everywhere);
            (f.account, f.query, f.limit) = (account, q.clone(), most);
            if f.query.place == Some(Role::Junk) {
                f.query.place = None;
            }
            let mut of = vec![];
            for r in self.list(&f)? {
                let mut v = r.messages.iter().filter_map(|id| self.message(*id).transpose()).collect::<R<Vec<_>>>()?;
                // What is not from whom it says is no answer to anything
                v.retain(|m| m.role != Role::Drafts && m.head.auth != message::Auth::Fail);
                v.sort_by_key(|m| (std::cmp::Reverse(m.head.date), m.role as i64));
                // A long conversation leaves room for others
                v.dedup_by_key(|m| (m.head.date, m.head.message_id.clone()));
                v.truncate(3);
                of.extend(v);
            }
            all.push(of.into_iter());
        }
        let (mut out, mut seen): (Vec<Message>, HashSet<String>) = (vec![], HashSet::new());
        let mut any = true;
        while any && out.len() < most {
            any = false;
            for of in &mut all {
                for m in of.by_ref() {
                    if seen.insert(self.name_of(m.id)?) {
                        out.push(m);
                        any = true;
                        break;
                    }
                }
            }
        }
        out.truncate(most);
        Ok(out)
    }

    pub fn counts(&self) -> R<Counts> {
        let c = self.r();
        let one = |sql: &str| c.query_row(sql, [], |r| r.get::<_, i64>(0)).map(|n| usize::try_from(n).unwrap_or(0)).map_err(e);
        let mut k = Counts {
            snoozed: one("SELECT count(DISTINCT thread) FROM messages INDEXED BY asleep WHERE snoozed IS NOT NULL")?,
            drafts: one("SELECT count(*) FROM drafts")? + one(&format!("SELECT count(*) {ELSEWHERE}"))?,
            outbox: one("SELECT count(*) FROM outbox")?,
            ..Counts::default()
        };
        let mut q = c
            .prepare(&format!(
                "SELECT k, count(*) FROM (SELECT MIN({KIND}) k FROM folders f CROSS JOIN messages m INDEXED BY unread ON m.folder = f.id LEFT JOIN senders s ON s.email = m.from_email WHERE f.role = 0 AND m.seen = 0 AND m.snoozed IS NULL GROUP BY m.thread) GROUP BY k"
            ))
            .map_err(e)?;
        for r in q.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).map_err(e)? {
            let (kind, n) = r.map_err(e)?;
            let n = usize::try_from(n).unwrap_or(0);
            k.categories[Category::from_number(kind) as usize] += n;
            k.inbox += n;
        }
        Ok(k)
    }

    // ── What the user does ──────────────────────────────────────────────

    /// Read or unread, or with a star or without.
    pub fn mark(&self, ids: &[i64], star: bool, on: bool) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let column = if star { "starred" } else { "seen" };
        for id in ids {
            // The same message in other folders goes along
            let changed = t
                .execute(&format!("UPDATE messages SET {column} = ?2 WHERE hash = (SELECT hash FROM messages WHERE id = ?1) AND account = (SELECT account FROM messages WHERE id = ?1) AND {column} != ?2"), params![id, on])
                .map_err(e)?;
            if changed > 0 {
                // The last word counts, also when an earlier is to be tried again
                t.execute(
                    "DELETE FROM ops WHERE begun = 0 AND json_extract(op, '$.Flag.message') = ?1 AND json_extract(op, '$.Flag.star') = ?2",
                    params![id, star],
                )
                .map_err(e)?;
                queue(&t, *id, &Op::Flag { message: *id, star, on }, 0)?;
            }
        }
        t.commit().map_err(e)
    }

    /// Moves to the account's folder with that role. Returns what is needed
    /// to take it back, which can be done for `patience` seconds.
    pub fn move_to(&self, ids: &[i64], role: Role, patience: i64) -> R<Vec<(i64, Op)>> {
        let mut undo = vec![];
        let mut missing = false;
        let all: Vec<Message> = ids.iter().filter_map(|id| self.message(*id).transpose()).collect::<R<_>>()?;
        // A conversation is put away, and not the user's own part of it: that
        // stays among the sent, unless it is all there is
        let drafts = all.iter().all(|m| m.role == Role::Drafts);
        let mut own = role != Role::Junk && all.iter().all(|m| matches!(m.role, Role::Sent | Role::Drafts));
        // One that nobody answered goes from the inbox, and is still sent
        let back = {
            let c = self.c();
            let mut n = 0;
            for m in &all {
                n += c.execute("UPDATE messages SET back = 0 WHERE id = ?1 AND back = 1", [m.id]).map_err(e)?;
            }
            n > 0
        };
        if back && matches!(role, Role::Archive | Role::Inbox) {
            own = false;
        }
        // Nor what is being written in it
        for m in all.into_iter().filter(|m| (own || m.role != Role::Sent) && (drafts || m.role != Role::Drafts)) {
            match self.folder_of(m.account, role)? {
                Some(to) => undo.extend(self.move_one(&m, to, patience)?),
                None => missing = true,
            }
        }
        if missing && undo.is_empty() {
            let name = role.words();
            return Err(format!("{}: {name}", tr("Kontot har ingen sådan mapp", "The account has no such folder")));
        }
        Ok(undo)
    }

    pub fn move_to_folder(&self, ids: &[i64], to: i64, patience: i64) -> R<Vec<(i64, Op)>> {
        let mut undo = vec![];
        for id in ids {
            if let Some(m) = self.message(*id)? {
                undo.extend(self.move_one(&m, to, patience)?);
            }
        }
        Ok(undo)
    }

    fn move_one(&self, m: &Message, to: i64, patience: i64) -> R<Option<(i64, Op)>> {
        if m.folder == to {
            return Ok(None);
        }
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let same: Option<i64> = t.query_row("SELECT account FROM folders WHERE id = ?1", [to], |r| r.get(0)).optional().map_err(e)?;
        if same != Some(m.account) {
            return Err(tr("Mejl flyttas bara inom sitt konto.", "Mail is only moved within its account.").into());
        }
        // Gone from where it was, and not back when it comes
        t.execute("UPDATE messages SET folder = ?2, uid = NULL, snoozed = NULL, back = 0 WHERE id = ?1", params![m.id, to]).map_err(e)?;
        let op = Op::Move {
            message: m.id,
            from: m.folder,
            uid: m.uid,
            to,
            message_id: m.head.message_id.clone(),
            validity: validity_of(&t, m.folder)?,
        };
        let id = queue(&t, m.id, &op, when::now() + patience)?;
        t.commit().map_err(e)?;
        Ok(id.map(|id| (id, op)))
    }

    /// Takes back what has not been done yet; those that it was too late for
    /// are moved again.
    pub fn undo(&self, moves: &[(i64, Op)]) -> R<()> {
        for (id, op) in moves {
            let Op::Move { message, from, uid, validity, .. } = op else { continue };
            let waiting = {
                let c = self.c();
                c.execute("DELETE FROM ops WHERE id = ?1 AND begun = 0", [id]).map_err(e)? > 0
            };
            if waiting {
                self.c().execute(&format!("{BACK} WHERE id = ?1"), params![message, from, uid, validity]).map_err(e)?;
            } else {
                self.move_to_folder(&[*message], *from, 0)?;
            }
        }
        Ok(())
    }

    /// For good. Only what is in the trash or among the spam.
    pub fn delete(&self, ids: &[i64]) -> R<()> {
        for id in ids {
            let Some(m) = self.message(*id)? else { continue };
            if !matches!(m.role, Role::Trash | Role::Junk) {
                continue;
            }
            let mut c = self.c();
            let t = c.transaction().map_err(e)?;
            let validity = validity_of(&t, m.folder)?;
            queue(&t, m.id, &Op::Delete { from: m.folder, uid: m.uid, message_id: m.head.message_id.clone(), validity, own: false }, 0)?;
            drop_message(&t, m.id)?;
            t.commit().map_err(e)?;
        }
        Ok(())
    }

    /// Out of the inbox until then, or back now.
    pub fn snooze(&self, ids: &[i64], until: Option<i64>) -> R<()> {
        let c = self.c();
        for id in ids {
            c.execute("UPDATE messages SET snoozed = ?2 WHERE id = ?1", params![id, until]).map_err(e)?;
        }
        Ok(())
    }

    /// Those whose time has come go back to the top of the inbox.
    pub fn wake(&self, now: i64) -> R<Vec<i64>> {
        let c = self.c();
        let mut q = c.prepare("UPDATE messages SET sort = snoozed, snoozed = NULL, back = folder NOT IN (SELECT id FROM folders WHERE role = 0) WHERE snoozed <= ?1 RETURNING id").map_err(e)?;
        q.query_map([now], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    // ── To be done on the server ────────────────────────────────────────

    pub fn waiting(&self, account: i64, now: i64) -> R<Vec<Waiting>> {
        let c = self.r();
        let mut q = c
            .prepare(&format!(
                "SELECT id, op FROM ops WHERE account = ?1 AND not_before <= ?2 AND begun = 0 AND {FREE} ORDER BY id LIMIT 200"
            ))
            .map_err(e)?;
        let v = q.query_map([account, now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(e)?;
        let v: Vec<(i64, String)> = v.collect::<Result<_, _>>().map_err(e)?;
        Ok(v.into_iter().filter_map(|(id, op)| Some(Waiting { id, op: serde_json::from_str(&op).ok()? })).collect())
    }

    /// When the next one that waits can be done.
    pub fn next_op(&self, account: i64) -> R<Option<i64>> {
        self.r().query_row(&format!("SELECT MIN(not_before) FROM ops WHERE account = ?1 AND {FREE}"), [account], |r| r.get(0)).map_err(e)
    }

    /// When the next one is to be sent.
    pub fn next_post(&self, account: i64) -> R<Option<i64>> {
        self.r()
            .query_row("SELECT MIN(send_at) FROM outbox WHERE account = ?1 AND error IS NULL AND sending = 0", [account], |r| r.get(0))
            .map_err(e)
    }

    /// Just before they are done. Those that the user has taken back are left
    /// out.
    pub fn begin(&self, ops: &[Waiting]) -> R<Vec<Waiting>> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let mut v = vec![];
        for w in ops {
            if t.execute("UPDATE ops SET begun = 1 WHERE id = ?1 AND begun = 0", [w.id]).map_err(e)? > 0 {
                v.push(w.clone());
            }
        }
        t.commit().map_err(e)?;
        Ok(v)
    }

    /// A new connection: what was begun on the last may not have been done.
    pub fn begin_again(&self, account: i64) -> R<()> {
        self.c().execute("UPDATE ops SET begun = 0 WHERE account = ?1", [account]).map_err(e)?;
        Ok(())
    }

    pub fn done(&self, op: i64) -> R<()> {
        self.c().execute("DELETE FROM ops WHERE id = ?1", [op]).map_err(e)?;
        Ok(())
    }

    pub fn all_done(&self, ops: &[Waiting]) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        for w in ops {
            t.execute("DELETE FROM ops WHERE id = ?1", [w.id]).map_err(e)?;
        }
        t.commit().map_err(e)
    }

    /// It did not go. Tried a few times; then the list shows what the server
    /// has. Returns true when it was given up.
    pub fn failed(&self, w: &Waiting) -> R<bool> {
        let tries: i64 = {
            let c = self.c();
            c.execute("UPDATE ops SET tries = tries + 1, not_before = ?2, begun = 0 WHERE id = ?1", params![w.id, when::now() + 30])
                .map_err(e)?;
            c.query_row("SELECT tries FROM ops WHERE id = ?1", [w.id], |r| r.get(0)).optional().map_err(e)?.unwrap_or(0)
        };
        if tries < 4 {
            return Ok(false);
        }
        self.done(w.id)?;
        if let Op::Move { message, from, uid, validity, .. } = &w.op {
            self.c().execute(&format!("{BACK} WHERE id = ?1 AND uid IS NULL"), params![message, from, uid, validity]).map_err(e)?;
        }
        Ok(true)
    }

    // ── Out ─────────────────────────────────────────────────────────────

    pub fn send(&self, account: i64, draft: &Draft, built: &Built, at: i64) -> R<i64> {
        self.send_saved(None, account, draft, built, at)
    }

    /// `saved`: the draft that it was, which is not among the drafts any more.
    pub fn send_saved(&self, saved: Option<i64>, account: i64, draft: &Draft, built: &Built, at: i64) -> R<i64> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let id = number(&t)?;
        let mut draft = draft.clone();
        if let Some((of, was, (trying, _))) = saved.map(|s| saved_draft(&t, s)).transpose()?.flatten() {
            (draft.copy, draft.mine) = (was.copy, was.mine);
            // It may have come there though nobody heard of it
            forget(&t, of, &trying)?;
        }
        t.execute(
            "INSERT INTO outbox(id, account, draft, raw, message_id, recipients, send_at) VALUES(?7, ?1, ?2, ?3, ?4, ?5, ?6)",
            params![account, json(&draft), built.raw, built.message_id, json(&built.recipients), at, id],
        )
        .map_err(e)?;
        if let Some(s) = saved {
            t.execute("DELETE FROM drafts WHERE id = ?1", [s]).map_err(e)?;
        }
        t.commit().map_err(e)?;
        Ok(id)
    }

    pub fn outbox(&self) -> R<Vec<Outgoing>> {
        self.outgoing("1 = 1 ORDER BY send_at", &[])
    }

    fn outgoing(&self, which: &str, args: &[i64]) -> R<Vec<Outgoing>> {
        let c = self.r();
        let mut q = c
            .prepare(&format!("SELECT id, account, draft, raw, message_id, recipients, send_at, error FROM outbox WHERE {which}"))
            .map_err(e)?;
        let v = q.query_map(params_from_iter(args), |r| {
            Ok(Outgoing {
                id: r.get(0)?,
                account: r.get(1)?,
                draft: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                built: Built {
                    raw: r.get(3)?,
                    message_id: r.get(4)?,
                    recipients: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                },
                send_at: r.get(6)?,
                error: r.get::<_, Option<String>>(7)?.map(|s| if s == NO_SMTP { no_smtp().into() } else { s }),
            })
        });
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// The account can send in another way now, and what waited for that goes.
    pub fn send_waiting(&self, account: i64) -> R<()> {
        self.c()
            .execute(
                "UPDATE outbox SET error = NULL, tries = 0, send_at = ?2 WHERE account = ?1 AND sending = 0 AND error = ?3",
                params![account, when::now(), NO_SMTP],
            )
            .map_err(e)?;
        Ok(())
    }

    /// The next one to send now. From here on it cannot be taken back.
    pub fn take_outgoing(&self, account: i64, now: i64) -> R<Option<Outgoing>> {
        let Some(o) = self
            .outgoing("account = ?1 AND send_at <= ?2 AND error IS NULL AND sending = 0 ORDER BY send_at LIMIT 1", &[account, now])?
            .pop()
        else {
            return Ok(None);
        };
        let taken = self.c().execute("UPDATE outbox SET sending = 1 WHERE id = ?1 AND sending = 0", [o.id]).map_err(e)?;
        Ok((taken > 0).then_some(o))
    }

    /// Takes one back, if it has not begun to go.
    pub fn unsend(&self, id: i64) -> R<Option<Outgoing>> {
        let o = self.outgoing("id = ?1 AND sending = 0", &[id])?.pop();
        let gone = self.c().execute("DELETE FROM outbox WHERE id = ?1 AND sending = 0", [id]).map_err(e)?;
        Ok(o.filter(|_| gone > 0))
    }

    /// It has gone. `id`: what the server calls it.
    pub fn sent(&self, o: &Outgoing, id: Given) -> R<()> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        if let Some(d) = o.draft.remind.filter(|_| !o.draft.robot) {
            t.execute(
                "INSERT OR REPLACE INTO awaits(account, message_id, at, subject) VALUES(?1, ?2, ?3, ?4)",
                params![
                    o.account,
                    if let Given::New(id) = &id { id } else { &o.built.message_id },
                    when::now() + i64::from(d) * 86_400,
                    (id == Given::Unknown).then(|| message::head(&o.built.raw).subject)
                ],
            )
            .map_err(e)?;
        }
        t.execute("DELETE FROM outbox WHERE id = ?1", [o.id]).map_err(e)?;
        let_go(&t, &o.draft.source)?;
        for r in o.built.recipients.iter().filter(|_| !o.draft.robot) {
            t.execute(
                "INSERT INTO senders(email, written) VALUES(?1, 1) ON CONFLICT(email) DO UPDATE SET written = written + 1",
                [r.to_lowercase()],
            )
            .map_err(e)?;
        }
        if !o.draft.answers.is_empty() {
            t.execute(
                "UPDATE messages SET answered = 1 WHERE account = ?1 AND thread IN (SELECT thread FROM refs WHERE account = ?1 AND message_id = ?2) AND json_extract(head, '$.message_id') = ?2",
                params![o.account, o.draft.answers],
            )
            .map_err(e)?;
        }
        t.commit().map_err(e)?;
        drop(c);
        // It has gone, whatever comes of the draft
        let _ = self.trash_copy(&o.draft.copy);
        let _ = self.forget(o.account, &o.draft.mine);
        Ok(())
    }

    /// `Some`: the user has to do something. `None`: it is tried again, with
    /// longer and longer between. Returns how many times it has been tried.
    pub fn not_sent(&self, id: i64, error: Option<&str>) -> R<u32> {
        self.c()
            .query_row(
                "UPDATE outbox SET sending = 0, error = ?2, tries = tries + 1, send_at = MAX(send_at, ?3 + MIN(20 << MIN(tries, 10), 1800)) WHERE id = ?1 RETURNING tries",
                params![id, error, when::now()],
                |r| r.get(0),
            )
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(e)
    }

    /// Those that were on their way when the account was begun with again.
    pub fn interrupted(&self, account: i64, error: &str) -> R<()> {
        self.c()
            .execute("UPDATE outbox SET sending = 0, error = ?2 WHERE account = ?1 AND sending = 1", params![account, error])
            .map_err(e)?;
        Ok(())
    }

    pub fn send_again(&self, id: i64, at: i64) -> R<()> {
        self.c().execute("UPDATE outbox SET error = NULL, tries = 0, send_at = ?2 WHERE id = ?1 AND sending = 0", [id, at]).map_err(e)?;
        Ok(())
    }

    /// What is known here of where it is on the server is newer than what the
    /// window has. It goes there when it has been quiet for a while.
    pub fn save_draft(&self, id: Option<i64>, account: i64, draft: &Draft) -> R<i64> {
        let mut c = self.c();
        let t = c.transaction().map_err(e)?;
        let was = id.map(|id| saved_draft(&t, id)).transpose()?.flatten();
        let id = id.map_or_else(|| number(&t), Ok)?;
        let mut draft = draft.clone();
        let (mut trying, mut there, mut left) = (String::new(), false, None);
        let looked: Option<String> =
            t.query_row("SELECT looked FROM drafts WHERE id = ?1 AND account = ?2", [id, account], |r| r.get(0)).optional().map_err(e)?;
        if let Some((of, was, t)) = was {
            (draft.copy, draft.mine) = (was.copy, was.mine);
            if of == account {
                (trying, there) = t;
            } else {
                // It was among the drafts of another account
                left = Some((of, [std::mem::take(&mut draft.mine), t.0]));
            }
        }
        t.execute(
            "INSERT OR REPLACE INTO drafts(id, account, draft, changed, due, trying, there, looked) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, account, json(&draft), when::now(), when::now() + QUIET, trying, there, looked.unwrap_or_default()],
        )
        .map_err(e)?;
        if let Some((of, ids)) = left {
            ids.iter().try_for_each(|i| forget(&t, of, i))?;
        }
        t.commit().map_err(e)?;
        Ok(id)
    }

    /// The user has left it for now, so it can go to the server.
    pub fn put_down(&self, draft: i64) -> R<bool> {
        let n = self.c().execute("UPDATE drafts SET due = MIN(due, ?2) WHERE id = ?1 AND due < ?3", [draft, when::now(), NEVER]);
        Ok(n.map_err(e)? > 0)
    }

    /// The next one that is to go to the server.
    pub fn draft_due(&self, account: i64, now: i64) -> R<Option<(i64, Draft)>> {
        self.r()
            .query_row("SELECT id, draft FROM drafts WHERE account = ?1 AND due <= ?2 ORDER BY due LIMIT 1", [account, now], |r| {
                Ok((r.get(0)?, serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default()))
            })
            .optional()
            .map_err(e)
    }

    pub fn next_draft(&self, account: i64) -> R<Option<i64>> {
        self.r().query_row("SELECT MIN(due) FROM drafts WHERE account = ?1 AND due < ?2", [account, NEVER], |r| r.get(0)).map_err(e)
    }

    /// It does not go there now, but then, or not until it has been changed.
    /// Unless it has been already, while that was found out. What is there is
    /// not what is here, so it still counts as changed.
    pub fn draft_waits(&self, draft: i64, tried: &Draft, until: Option<i64>) -> R<()> {
        let c = self.c();
        if saved_draft(&c, draft)?.is_some_and(|(_, d, _)| d == *tried) {
            c.execute("UPDATE drafts SET due = ?2 WHERE id = ?1", params![draft, until.unwrap_or(NEVER)]).map_err(e)?;
        }
        Ok(())
    }

    /// Just before it goes there. The last try may have come through though
    /// nobody heard of it. False when it is gone from here.
    pub fn draft_goes(&self, draft: i64, message_id: &str) -> R<bool> {
        let c = self.c();
        let Some((account, _, (trying, _))) = saved_draft(&c, draft)? else { return Ok(false) };
        forget(&c, account, &trying)?;
        // If the line breaks on the way, all else comes before the next try
        let again = when::now() + AGAIN;
        c.execute("UPDATE drafts SET trying = ?2, due = MAX(due, ?3) WHERE id = ?1", params![draft, message_id, again]).map_err(e)?;
        Ok(true)
    }

    /// It is there now, in place of what was there before.
    pub fn draft_went(&self, draft: i64, account: i64, sent: &Draft, message_id: &str) -> R<()> {
        let copy = {
            let mut c = self.c();
            let t = c.transaction().map_err(e)?;
            let copy = match saved_draft(&t, draft)? {
                Some((of, d, (trying, _))) if of == account && trying == message_id => {
                    let now = Draft { mine: message_id.into(), copy: String::new(), ..d.clone() };
                    // Changed on its way: then it goes again
                    t.execute(
                        "UPDATE drafts SET draft = ?2, trying = '', there = 0, looked = '', due = CASE WHEN ?3 THEN NULL ELSE due END WHERE id = ?1",
                        params![draft, json(&now), d == *sent],
                    )
                    .map_err(e)?;
                    forget(&t, account, &d.mine)?;
                    d.copy
                }
                _ => {
                    forget(&t, account, message_id)?;
                    String::new()
                }
            };
            t.commit().map_err(e)?;
            copy
        };
        self.trash_copy(&copy).map(|_| ())
    }

    /// The drafts of the server have been looked through. One that was there
    /// and is not has been changed, sent or thrown away in another program,
    /// and what that has done counts, if nothing was done here. If something
    /// was, both are kept.
    pub fn drafts_seen(&self, folder: i64) -> R<usize> {
        const IT: &str = "FROM messages m WHERE m.folder = ?1 AND json_extract(m.head, '$.message_id') = json_extract(draft, '$.mine')";
        const LOOKS: &str = "m.hash || ' ' || m.size";
        // The same id, but not the same words
        let here = format!("EXISTS(SELECT 1 {IT} AND looked IN ('', {LOOKS}))");
        let c = self.c();
        let of = "account = (SELECT account FROM folders WHERE id = ?1) AND COALESCE(json_extract(draft, '$.mine'), '') != ''";
        let gone: Vec<String> = {
            let mut q = c
                .prepare(&format!("DELETE FROM drafts WHERE {of} AND there = 1 AND due IS NULL AND NOT {here} RETURNING COALESCE(json_extract(draft, '$.source'), '')"))
                .map_err(e)?;
            q.query_map([folder], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)?
        };
        for s in &gone {
            let_go(&c, s)?;
        }
        c.execute(
            &format!("UPDATE drafts SET there = 0, looked = '', draft = json_set(draft, '$.mine', '') WHERE {of} AND there = 1 AND looked != '' AND EXISTS(SELECT 1 {IT}) AND NOT {here}"),
            [folder],
        )
        .map_err(e)?;
        c.execute(
            &format!(
                "UPDATE drafts SET there = 1, looked = (SELECT {LOOKS} {IT} LIMIT 1) WHERE {of} AND there = 0 AND EXISTS(SELECT 1 {IT})"
            ),
            [folder],
        )
        .map_err(e)?;
        Ok(gone.len())
    }

    /// Takes away what Kuvert has put among the drafts on the server.
    pub fn forget(&self, account: i64, message_id: &str) -> R<()> {
        forget(&self.c(), account, message_id)
    }

    pub fn drafts(&self) -> R<Vec<Saved>> {
        let c = self.r();
        let mut q = c.prepare("SELECT id, account, draft, changed FROM drafts ORDER BY changed DESC, id DESC").map_err(e)?;
        let v = q.query_map([], |r| {
            Ok(Saved {
                id: r.get(0)?,
                account: r.get(1)?,
                draft: serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default(),
                changed: r.get(3)?,
                elsewhere: false,
            })
        });
        let mut all: Vec<Saved> = v.map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        let mut q = c
            .prepare(&format!("SELECT m.id, m.account, m.head, m.preview, m.date {ELSEWHERE} ORDER BY m.date DESC LIMIT 300"))
            .map_err(e)?;
        let v = q.query_map([], |r| {
            let h: Head = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
            let draft = Draft { to: write_list(&h.to), subject: h.subject, body: r.get(3)?, ..Draft::default() };
            Ok(Saved { id: r.get(0)?, account: r.get(1)?, draft, changed: r.get(4)?, elsewhere: true })
        });
        all.extend(v.map_err(e)?.collect::<Result<Vec<_>, _>>().map_err(e)?);
        all.sort_by_key(|s| std::cmp::Reverse(s.changed));
        Ok(all)
    }

    /// Gives what is known of it on the server.
    pub fn drop_draft(&self, id: i64) -> R<Option<Draft>> {
        let c = self.c();
        let Some((account, d, (trying, _))) = saved_draft(&c, id)? else { return Ok(None) };
        c.execute("DELETE FROM drafts WHERE id = ?1", [id]).map_err(e)?;
        forget(&c, account, &trying)?;
        let_go(&c, &d.source)?;
        Ok(Some(d))
    }

    /// The draft is thrown away, and what is on the server goes to the trash.
    pub fn trash_draft(&self, account: i64, d: &Draft) -> R<Vec<(i64, Op)>> {
        let mut moves = self.trash_copy(&d.copy)?;
        if !d.mine.is_empty() {
            let id = {
                let c = self.r();
                let sql = "SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder WHERE f.role = 5 AND m.account = ?1 AND json_extract(m.head, '$.message_id') = ?2";
                c.query_row(sql, params![account, d.mine], |r| r.get(0)).optional().map_err(e)?
            };
            match id {
                Some(id) => moves.extend(self.move_to(&[id], Role::Trash, 0)?),
                None => self.forget(account, &d.mine)?,
            }
        }
        Ok(moves)
    }

    /// One from the server, to go on with, if all of it has come.
    pub fn draft_from(&self, message: i64) -> R<Option<Draft>> {
        let Some(raw) = self.body(message)? else { return Ok(None) };
        Draft::from_server(&raw, &self.name_of(message)?).map(Some)
    }

    /// The one on the server has been sent from here, or thrown away.
    pub fn trash_copy(&self, copy: &str) -> R<Vec<(i64, Op)>> {
        if copy.is_empty() {
            return Ok(vec![]);
        }
        let ids: Vec<i64> = {
            let c = self.c();
            let mut q =
                c.prepare("SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder WHERE f.role = 5 AND m.hash = ?1").map_err(e)?;
            let v = q.query_map([copy], |r| r.get(0));
            v.map_err(e)?.collect::<Result<_, _>>().map_err(e)?
        };
        self.move_to(&ids, Role::Trash, 0)
    }

    // ── People ──────────────────────────────────────────────────────────

    /// From now on, mail from there is of that kind.
    pub fn teach(&self, email: &str, k: Category) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO senders(email, category) VALUES(?1, ?2) ON CONFLICT(email) DO UPDATE SET category = excluded.category",
                params![email.to_lowercase(), k.number()],
            )
            .map_err(e)?;
        Ok(())
    }

    /// Mail from there is always important, and is told of also when only that
    /// of some is.
    pub fn hold_dear(&self, a: &Address, on: bool) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO senders(email, name, dear) VALUES(?1, ?2, ?3) ON CONFLICT(email) DO UPDATE SET dear = excluded.dear",
                params![a.email.to_lowercase(), a.name, on],
            )
            .map_err(e)?;
        Ok(())
    }

    /// Where a message belongs by what the user has said of its sender, and
    /// whether the user cares most about that one.
    pub fn place_of(&self, message: i64) -> R<(Category, bool)> {
        let sql =
            format!("SELECT {KIND}, COALESCE(s.dear, 0) FROM messages m LEFT JOIN senders s ON s.email = m.from_email WHERE m.id = ?1");
        let found = self.r().query_row(&sql, [message], |r| Ok((Category::from_number(r.get(0)?), r.get(1)?)));
        Ok(found.optional().map_err(e)?.unwrap_or_default())
    }

    /// What comes from there goes to the spam from now on, or no more.
    pub fn block(&self, email: &str, on: bool) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO senders(email, blocked) VALUES(?1, ?2) ON CONFLICT(email) DO UPDATE SET blocked = excluded.blocked",
                params![email.to_lowercase(), on],
            )
            .map_err(e)?;
        Ok(())
    }

    /// Whom there is to block in a conversation: the one who wrote last, and
    /// is not the user.
    pub fn sender_in(&self, thread: i64, own: &[String]) -> R<Option<String>> {
        let all = self.thread(thread)?;
        let other =
            |m: &&Message| m.role != Role::Sent && !own.iter().any(|o| m.head.from.is(o)) && crate::address::valid(&m.head.from.email);
        Ok(all.iter().rev().find(other).map(|m| m.head.from.email.clone()))
    }

    /// Blocks a sender, and moves what came from there. The letters of others
    /// in the same conversation stay. False when the address was only
    /// borrowed: the one who has it has done nothing wrong.
    pub fn block_sender(&self, email: &str, ids: &[i64], patience: i64) -> R<(bool, Vec<(i64, Op)>)> {
        let mut from = vec![];
        let mut borrowed = false;
        for id in ids {
            if let Some(m) = self.message(*id)?.filter(|m| m.role != Role::Sent && m.head.from.is(email)) {
                borrowed |= m.head.auth == message::Auth::Fail;
                from.push(*id);
            }
        }
        if !borrowed {
            self.block(email, true)?;
        }
        // It is blocked, also when there is no such folder to move to
        Ok((!borrowed, self.move_to(&from, Role::Junk, patience).unwrap_or_default()))
    }

    pub fn is_muted(&self, thread: i64) -> R<bool> {
        self.r().query_row("SELECT 1 FROM muted WHERE thread = ?1", [thread], |_| Ok(())).optional().map(|r| r.is_some()).map_err(e)
    }

    /// What is in the inbox of the conversation that a message is an answer in.
    pub fn answered_in(&self, account: i64, answers: &str) -> R<Vec<i64>> {
        let c = self.r();
        let mut q = c
            .prepare("SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder WHERE f.role = 0 AND m.account = ?1 AND m.thread = (SELECT thread FROM refs WHERE account = ?1 AND message_id = ?2)")
            .map_err(e)?;
        let v = q.query_map(params![account, answers], |r| r.get(0));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// The newsletters that come, those that nobody reads first.
    pub fn subscriptions(&self) -> R<Vec<Subscription>> {
        let v: Vec<[i64; 3]> = {
            let c = self.r();
            // The same one in several folders is one. MAX makes the id that of the newest.
            let mut q = c
                .prepare(&format!("SELECT id, COUNT(*), SUM(NOT seen), MAX(date) FROM (SELECT m.id, m.account, m.from_email, m.seen, m.date FROM messages m JOIN folders f ON f.id = m.folder WHERE m.category = ?1 AND m.date > ?2 AND f.role NOT IN (1, 3, 4, 5) AND {NOT_THROWN} GROUP BY m.account, m.hash) GROUP BY account, from_email"))
                .map_err(e)?;
            let since = when::now() - HALF_A_YEAR;
            let v = q.query_map(params![Category::News.number(), since], |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]));
            v.map_err(e)?.collect::<Result<_, _>>().map_err(e)?
        };
        let mut all = vec![];
        for [id, count, unread] in v {
            if let Some(newest) = self.message(id)?.filter(|m| m.head.unsubscribe.any()) {
                let only_last = self.only_last(&newest.head.from.email)?;
                all.push(Subscription { newest, count, unread, only_last });
            }
        }
        all.sort_by_key(|s| std::cmp::Reverse((s.unread, s.count, s.newest.head.date)));
        Ok(all)
    }

    fn only_last(&self, email: &str) -> R<bool> {
        let sql = "SELECT 1 FROM senders WHERE email = ?1 AND only_last = 1";
        self.r().query_row(sql, [email.to_lowercase()], |_| Ok(())).optional().map(|r| r.is_some()).map_err(e)
    }

    pub fn keep_only_last(&self, email: &str, on: bool) -> R<()> {
        let sql = "INSERT INTO senders(email, only_last) VALUES(?1, ?2) ON CONFLICT(email) DO UPDATE SET only_last = excluded.only_last";
        self.c().execute(sql, params![email.to_lowercase(), on]).map(|_| ()).map_err(e)
    }

    /// The newsletters from there in the inbox, except for the last, go to the
    /// trash. One that somebody else has sent is not counted, and those with a
    /// star or that are snoozed are kept.
    pub fn throw_older(&self, account: i64, email: &str, patience: i64) -> R<Vec<(i64, Op)>> {
        let ids: Vec<i64> = {
            let c = self.r();
            let mut q = c
                .prepare("SELECT m.id FROM messages m JOIN folders f ON f.id = m.folder WHERE m.account = ?1 AND m.from_email = ?2 AND m.category = ?3 AND f.role = 0 AND m.snoozed IS NULL ORDER BY m.date DESC, m.id DESC")
                .map_err(e)?;
            let v = q.query_map(params![account, email.to_lowercase(), Category::News.number()], |r| r.get(0));
            v.map_err(e)?.collect::<Result<_, _>>().map_err(e)?
        };
        let mut old = vec![];
        for id in ids {
            old.extend(self.message(id)?.filter(|m| m.head.auth != message::Auth::Fail));
        }
        let old: Vec<i64> = old.iter().skip(1).filter(|m| !m.flags.starred).map(|m| m.id).collect();
        if old.is_empty() { Ok(vec![]) } else { self.move_to(&old, Role::Trash, patience) }
    }

    /// The newsletters from there that `subscriptions` counted.
    /// One of each: Gmail takes away the others itself.
    pub fn letters_from(&self, account: i64, email: &str) -> R<Vec<i64>> {
        let since = when::now() - HALF_A_YEAR;
        let c = self.r();
        let mut q = c
            .prepare(&format!("SELECT m.id, MIN(f.role) FROM messages m JOIN folders f ON f.id = m.folder WHERE m.account = ?1 AND m.from_email = ?2 AND m.category = ?3 AND m.date > ?4 AND m.starred = 0 AND f.role NOT IN (1, 3, 4, 5) AND {NOT_THROWN} GROUP BY m.hash"))
            .map_err(e)?;
        let v = q.query_map(params![account, email.to_lowercase(), Category::News.number(), since], |r| r.get(0));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// What comes from there goes to that folder from now on, or nowhere else
    /// than the inbox.
    pub fn set_rule(&self, account: i64, email: &str, folder: Option<i64>) -> R<()> {
        let c = self.c();
        match folder {
            Some(f) => c.execute(
                "INSERT OR REPLACE INTO rules(account, email, folder, since) VALUES(?1, ?2, ?3, ?4)",
                params![account, email, f, when::now()],
            ),
            None => c.execute("DELETE FROM rules WHERE account = ?1 AND email = ?2", params![account, email]),
        }
        .map_err(e)?;
        Ok(())
    }

    /// What the user has written before, without what was quoted: first to the
    /// same person, and then the newest.
    pub fn written(&self, account: i64, to: &str, most: usize) -> R<Vec<String>> {
        let ids: Vec<i64> = {
            let c = self.r();
            let mut q = c
                .prepare("SELECT id FROM (SELECT m.id, m.hash, m.head, m.date FROM messages m JOIN folders f ON f.id = m.folder WHERE f.role = 1 AND m.account = ?1 AND m.worded = 1 AND m.size < 2000000 ORDER BY m.date DESC LIMIT 400) ORDER BY json_extract(head, '$.to[0].email') = ?2 COLLATE NOCASE DESC, date DESC LIMIT 30")
                .map_err(e)?;
            let v = q.query_map(params![account, to], |r| r.get(0)).map_err(e)?;
            v.collect::<Result<_, _>>().map_err(e)?
        };
        let mut v: Vec<String> = vec![];
        for id in ids {
            if v.len() == most {
                break;
            }
            let Some(raw) = self.body(id)? else { continue };
            // Answers written between the lines have the words of others there
            let words = message::body(&raw).page.words(false, false);
            let words = words.lines().filter(|l| !l.trim_start().starts_with('>')).collect::<Vec<_>>().join("\n").trim().to_string();
            // "Ok" says nothing of how somebody writes
            if words.len() > 25 && !v.contains(&words) {
                v.push(words);
            }
        }
        Ok(v)
    }

    /// The account, the sender and the folder of each.
    pub fn rules(&self) -> R<Vec<(i64, String, i64)>> {
        let c = self.r();
        let mut q = c.prepare("SELECT account, email, folder FROM rules ORDER BY email, account").map_err(e)?;
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    pub fn blocked(&self) -> R<Vec<Address>> {
        let c = self.r();
        let mut q = c.prepare("SELECT name, email FROM senders WHERE blocked = 1 ORDER BY email").map_err(e)?;
        let v = q.query_map([], |r| Ok(Address { name: r.get(0)?, email: r.get(1)? }));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// What comes to these conversations goes past the inbox, or no more.
    pub fn mute(&self, ids: &[i64], on: bool) -> R<()> {
        let c = self.c();
        for id in ids {
            let sql = if on {
                "INSERT OR IGNORE INTO muted(account, thread) SELECT account, thread FROM messages WHERE id = ?1"
            } else {
                "DELETE FROM muted WHERE (account, thread) IN (SELECT account, thread FROM messages WHERE id = ?1)"
            };
            c.execute(sql, [id]).map_err(e)?;
        }
        Ok(())
    }

    // ── Templates and invitations ───────────────────────────────────────

    pub fn templates(&self) -> R<Vec<Template>> {
        let c = self.r();
        let mut q = c.prepare("SELECT id, name, body FROM templates ORDER BY name").map_err(e)?;
        let v = q.query_map([], |r| Ok(Template { id: r.get(0)?, name: r.get(1)?, body: r.get(2)? }));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// One with the same name is replaced.
    pub fn save_template(&self, name: &str, body: &str) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO templates(name, body) VALUES(?1, ?2) ON CONFLICT(name) DO UPDATE SET body = excluded.body",
                params![name.trim(), body],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn drop_template(&self, id: i64) -> R<()> {
        self.c().execute("DELETE FROM templates WHERE id = ?1", [id]).map_err(e)?;
        Ok(())
    }

    /// Several that are often written to together. The body is who they are.
    pub fn groups(&self) -> R<Vec<Template>> {
        let c = self.r();
        let mut q = c.prepare("SELECT id, name, members FROM groups ORDER BY name").map_err(e)?;
        let v = q.query_map([], |r| Ok(Template { id: r.get(0)?, name: r.get(1)?, body: r.get(2)? }));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    /// One with the same name is replaced.
    pub fn save_group(&self, name: &str, members: &[Address]) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO groups(name, members) VALUES(?1, ?2) ON CONFLICT(name) DO UPDATE SET members = excluded.members",
                params![name.trim(), crate::address::write_list(members)],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn drop_group(&self, id: i64) -> R<()> {
        self.c().execute("DELETE FROM groups WHERE id = ?1", [id]).map_err(e)?;
        Ok(())
    }

    /// Whether a draft, or something that is to be sent, has a file with this
    /// in its path. If in doubt, one has.
    pub fn has_file(&self, part: &str) -> bool {
        let sql =
            "SELECT EXISTS(SELECT 1 FROM drafts WHERE instr(draft, ?1) > 0) OR EXISTS(SELECT 1 FROM outbox WHERE instr(draft, ?1) > 0)";
        self.r().query_row(sql, [part], |r| r.get(0)).unwrap_or(true)
    }

    /// Searches that the user has kept: what they are called, and what is
    /// written in the field.
    pub fn searches(&self) -> R<Vec<Template>> {
        let c = self.r();
        let mut q = c.prepare("SELECT id, name, query FROM searches ORDER BY id").map_err(e)?;
        let v = q.query_map([], |r| Ok(Template { id: r.get(0)?, name: r.get(1)?, body: r.get(2)? }));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }

    pub fn save_search(&self, name: &str, query: &str) -> R<()> {
        self.c()
            .execute(
                "INSERT INTO searches(name, query) VALUES(?1, ?2) ON CONFLICT(query) DO UPDATE SET name = excluded.name",
                params![name.trim(), query.trim()],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn drop_search(&self, id: i64) -> R<()> {
        self.c().execute("DELETE FROM searches WHERE id = ?1", [id]).map_err(e)?;
        Ok(())
    }

    /// What the user has answered to an invitation.
    pub fn replied(&self, uid: &str) -> R<Option<i64>> {
        self.r().query_row("SELECT answer FROM replies WHERE uid = ?1", [uid], |r| r.get(0)).optional().map_err(e)
    }

    pub fn set_reply(&self, uid: &str, answer: i64) -> R<()> {
        self.c().execute("INSERT OR REPLACE INTO replies(uid, answer) VALUES(?1, ?2)", params![uid, answer]).map_err(e)?;
        Ok(())
    }

    pub fn known(&self, m: &Message) -> R<Known> {
        let c = self.r();
        let email = m.head.from.email.to_lowercase();
        let written = |email: &str| -> R<i64> {
            Ok(c.query_row("SELECT written FROM senders WHERE email = ?1", [email], |r| r.get(0)).optional().map_err(e)?.unwrap_or(0))
        };
        let written_to = written(&email)? > 0;
        let before: i64 = c
            .query_row("SELECT count(DISTINCT hash) FROM messages WHERE from_email = ?1 AND date < ?2", params![email, m.head.date], |r| {
                r.get(0)
            })
            .map_err(e)?;
        let mut q =
            c.prepare("SELECT DISTINCT substr(email, instr(email, '@') + 1) FROM senders WHERE written > 0 LIMIT 2000").map_err(e)?;
        let domains = q.query_map([], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
        Ok(Known { first_time: !written_to && before == 0, written_to, domains })
    }

    /// Whom the user may mean, those most written to first.
    pub fn people(&self, start: &str, limit: usize) -> R<Vec<Address>> {
        let like = format!("{}%", start.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let c = self.r();
        let mut q = c
            .prepare(
                "SELECT s.name, s.email FROM senders s WHERE (s.email LIKE ?1 ESCAPE '\\' OR s.name LIKE ?1 ESCAPE '\\' OR s.name LIKE '% ' || ?1 ESCAPE '\\') AND (s.written > 0 OR s.email NOT LIKE '%reply%') ORDER BY s.written DESC, s.seen DESC LIMIT ?2",
            )
            .map_err(e)?;
        let v = q.query_map(params![like, limit as i64], |r| Ok(Address { name: r.get(0)?, email: r.get(1)? }));
        v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
    }
}

fn leaving(t: &Connection, folder: i64) -> R<HashSet<u32>> {
    let mut q = t
        .prepare_cached(
            "SELECT o.uid FROM (SELECT account, COALESCE(json_extract(op, '$.Move.from'), json_extract(op, '$.Delete.from')) place, COALESCE(json_extract(op, '$.Move.uid'), json_extract(op, '$.Delete.uid')) uid, COALESCE(json_extract(op, '$.Move.validity'), json_extract(op, '$.Delete.validity')) validity FROM ops) o JOIN folders f ON f.id = o.place AND f.account = o.account AND f.validity = o.validity WHERE f.id = ?1 AND o.uid IS NOT NULL",
        )
        .map_err(e)?;
    let v = q.query_map([folder], |r| r.get(0));
    v.map_err(e)?.collect::<Result<_, _>>().map_err(e)
}

/// The account of a draft, what is saved, and its `trying` and `there`.
#[allow(clippy::type_complexity)]
fn saved_draft(c: &Connection, id: i64) -> R<Option<(i64, Draft, (String, bool))>> {
    c.query_row("SELECT account, draft, trying, there FROM drafts WHERE id = ?1", [id], |r| {
        Ok((r.get(0)?, serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default(), (r.get(2)?, r.get(3)?)))
    })
    .optional()
    .map_err(e)
}

fn forget(t: &Connection, account: i64, message_id: &str) -> R<()> {
    if message_id.is_empty() {
        return Ok(());
    }
    let folder =
        t.query_row("SELECT id, validity FROM folders WHERE account = ?1 AND role = 5 LIMIT 1", [account], |r| Ok((r.get(0)?, r.get(1)?)));
    let Some((from, validity)) = folder.optional().map_err(e)? else { return Ok(()) };
    let here: Option<(i64, Option<u32>)> = t
        .query_row(
            "SELECT id, uid FROM messages WHERE folder = ?1 AND json_extract(head, '$.message_id') = ?2",
            params![from, message_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(e)?;
    let op = Op::Delete { from, uid: here.and_then(|h| h.1), message_id: message_id.into(), validity, own: true };
    let id = number(t)?;
    t.execute("INSERT INTO ops(id, account, op, not_before) VALUES(?1, ?2, ?3, 0)", params![id, account, json(&op)]).map_err(e)?;
    if let Some((id, _)) = here {
        drop_message(t, id)?;
    }
    Ok(())
}

fn validity_of(t: &Connection, folder: i64) -> R<u32> {
    t.query_row("SELECT validity FROM folders WHERE id = ?1", [folder], |r| r.get(0)).map_err(e)
}

fn queue(t: &Connection, message: i64, op: &Op, not_before: i64) -> R<Option<i64>> {
    let id = number(t)?;
    t.execute(
        "INSERT INTO ops(id, account, op, not_before) SELECT ?4, account, ?2, ?3 FROM messages WHERE id = ?1",
        params![message, json(op), not_before, id],
    )
    .map_err(e)?;
    Ok(Some(id))
}

fn drop_message(t: &Connection, id: i64) -> R<()> {
    let hash: String = t.query_row("SELECT hash FROM messages WHERE id = ?1", [id], |r| r.get(0)).map_err(e)?;
    t.execute("DELETE FROM words WHERE rowid = ?1", [id]).map_err(e)?;
    t.execute("DELETE FROM messages WHERE id = ?1", [id]).map_err(e)?;
    let_go(t, &hash)
}

/// The body of a message that may have been the last to use it.
fn let_go(t: &Connection, hash: &str) -> R<()> {
    if hash.is_empty() {
        return Ok(());
    }
    t.execute(
        "DELETE FROM bodies WHERE hash = ?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE hash = ?1) AND NOT EXISTS(SELECT 1 FROM drafts WHERE json_extract(draft, '$.source') = ?1) AND NOT EXISTS(SELECT 1 FROM outbox WHERE json_extract(draft, '$.source') = ?1)",
        [hash],
    )
    .map_err(e)?;
    Ok(())
}

fn keep_names(t: &Connection, hash: &str, all: &[Attachment]) -> R<()> {
    t.execute("DELETE FROM attachments WHERE hash = ?1", [hash]).map_err(e)?;
    for a in all.iter().filter(|a| !a.inline) {
        t.execute(
            "INSERT INTO attachments(hash, place, name, mime, size) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![hash, a.index as i64, a.name, a.mime.to_lowercase(), a.size as i64],
        )
        .map_err(e)?;
    }
    Ok(())
}

/// What a message is found by: its text, what its files are called and what is
/// in them.
fn words_of(t: &Connection, hash: &str, body: &message::Body) -> R<String> {
    let mut s = body.page.words(false, true);
    for a in body.attachments.iter().filter(|a| !a.inline) {
        s.push('\n');
        s.push_str(&a.name);
    }
    let read: Option<String> = t.query_row("SELECT words FROM papers WHERE hash = ?1", [hash], |r| r.get(0)).optional().map_err(e)?;
    s.push('\n');
    s.push_str(&read.unwrap_or_default());
    Ok(s)
}

/// Whether somebody else has written in the conversation since. Also what has
/// been thrown away is an answer.
fn answered(c: &Connection, thread: i64, h: &Head) -> R<bool> {
    let any = "SELECT 1 FROM messages m JOIN folders f ON f.id = m.folder WHERE m.thread = ?1 AND m.date >= ?2 AND f.role NOT IN (1, 5) AND m.from_email != ?3 AND NOT COALESCE(json_extract(m.head, '$.auto'), 0) LIMIT 1";
    c.query_row(any, params![thread, h.date, h.from.email.to_lowercase()], |_| Ok(())).optional().map(|o| o.is_some()).map_err(e)
}

/// All that are the same message, in different folders.
fn index_all(t: &Connection, hash: &str, body: &message::Body) -> R<()> {
    let words = words_of(t, hash, body)?;
    let same: Vec<(i64, String)> = {
        let mut q = t.prepare("SELECT id, head FROM messages WHERE hash = ?1").map_err(e)?;
        let v = q.query_map([hash], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        v.collect::<Result<_, _>>().map_err(e)?
    };
    for (id, head) in same {
        index(t, id, &serde_json::from_str(&head).unwrap_or_default(), &words)?;
    }
    Ok(())
}

fn index(t: &Connection, id: i64, h: &Head, words: &str) -> R<()> {
    let people = |v: &[Address]| v.iter().map(|a| format!("{} {}", a.name, a.email)).collect::<Vec<_>>().join(" ");
    let to: Vec<Address> = h.to.iter().chain(&h.cc).cloned().collect();
    t.execute("DELETE FROM words WHERE rowid = ?1", [id]).map_err(e)?;
    t.execute(
        "INSERT INTO words(rowid, subject, people_from, people_to, body) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![id, h.subject, people(std::slice::from_ref(&h.from)), people(&to), words],
    )
    .map_err(e)?;
    Ok(())
}

/// The conversation that a message belongs to, or 0 for a new one. When it
/// ties together some that were apart, they become one.
fn thread_for(t: &Connection, account: i64, h: &Head) -> R<i64> {
    let mut found: Vec<i64> = vec![];
    for r in h.refs.iter().chain([&h.message_id]).filter(|r| !r.is_empty()) {
        if let Some(n) = t
            .query_row("SELECT thread FROM refs WHERE account = ?1 AND message_id = ?2", params![account, r], |r| r.get(0))
            .optional()
            .map_err(e)?
            && !found.contains(&n)
        {
            found.push(n);
        }
    }
    let Some(first) = found.iter().min().copied() else { return Ok(0) };
    if found.len() > 1 {
        // One that is muted must not make another silent, as anybody who
        // knows of both could do that
        let muted = |n: &i64| {
            t.query_row("SELECT 1 FROM muted WHERE thread = ?1 AND account = ?2", [*n, account], |_| Ok(()))
                .optional()
                .map(|r| r.is_some())
                .map_err(e)
        };
        let all: Vec<bool> = found.iter().map(muted).collect::<R<_>>()?;
        if all.contains(&false) {
            for n in &found {
                t.execute("DELETE FROM muted WHERE thread = ?1 AND account = ?2", [*n, account]).map_err(e)?;
            }
        }
    }
    for n in found.into_iter().filter(|n| *n != first) {
        t.execute("UPDATE messages SET thread = ?1 WHERE thread = ?2 AND account = ?3", [first, n, account]).map_err(e)?;
        t.execute("UPDATE refs SET thread = ?1 WHERE thread = ?2 AND account = ?3", [first, n, account]).map_err(e)?;
        t.execute("UPDATE OR REPLACE muted SET thread = ?1 WHERE thread = ?2 AND account = ?3", [first, n, account]).map_err(e)?;
    }
    Ok(first)
}

fn count_people(t: &Connection, role: Role, h: &Head) -> R<()> {
    let one = |a: &Address, column: &str| {
        if !crate::address::valid(&a.email) {
            return Ok(());
        }
        t.execute(
            &format!("INSERT INTO senders(email, name, {column}) VALUES(?1, ?2, 1) ON CONFLICT(email) DO UPDATE SET {column} = {column} + 1, name = CASE WHEN excluded.name = '' THEN name ELSE excluded.name END"),
            params![a.email.to_lowercase(), a.name],
        )
        .map(|_| ())
        .map_err(e)
    };
    match role {
        Role::Sent => h.to.iter().chain(&h.cc).try_for_each(|a| one(a, "written")),
        Role::Junk | Role::Trash => Ok(()),
        _ => one(&h.from, "seen"),
    }
}

/// "Anna, Bo, jag"
fn taking_part(all: &[(Head, String, i64, bool, Role)]) -> String {
    let mut v: Vec<String> = vec![];
    let many = all.iter().map(|(h, ..)| &h.from.email).collect::<HashSet<_>>().len() > 1;
    for (h, _, _, _, r) in all {
        let name = match (*r, many) {
            (Role::Sent, _) => tr("jag", "me").to_string(),
            (_, true) => h.from.short().split([' ', '@']).next().unwrap_or_default().to_string(),
            (_, false) => h.from.short().to_string(),
        };
        if !v.contains(&name) {
            v.push(name);
        }
    }
    if v.len() > 3 {
        let last = v.split_off(v.len() - 2);
        v.truncate(1);
        v.push("…".into());
        v.extend(last);
    }
    v.join(", ")
}

fn to_whom(h: &Head) -> String {
    let v: Vec<&str> = h.to.iter().chain(&h.cc).map(Address::short).take(3).collect();
    format!("{} {}", tr("Till:", "To:"), v.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrived(uid: u32, from: &str, subject: &str, id: &str, refs: &str, more: &str) -> Arrived {
        let header = format!("From: {from}\r\nTo: jag@exempel.se\r\nSubject: {subject}\r\nMessage-ID: <{id}>\r\nReferences: {refs}\r\nDate: Tue, 22 Dec 2026 10:00:{uid:02} +0100\r\n{more}\r\n").into_bytes();
        Arrived { uid, flags: Flags::default(), draft: false, size: 100, header, received: 5 }
    }

    /// An account with an inbox, a folder for what is sent, an archive and a trash.
    fn store() -> (Store, i64, [i64; 4]) {
        let s = Store::memory().unwrap();
        let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
        let f = [("INBOX", Role::Inbox), ("Sent", Role::Sent), ("All", Role::Archive), ("Trash", Role::Trash)];
        s.set_folders(a, &f.map(|(n, r)| (n.to_string(), n.to_string(), r))).unwrap();
        let ids = f.map(|(_, r)| s.folder_of(a, r).unwrap().unwrap());
        (s, a, ids)
    }

    fn inbox(s: &Store) -> Vec<Row> {
        s.list(&Filter::new(View::Role(Role::Inbox))).unwrap()
    }

    #[test]
    fn what_several_searches_find() {
        let (s, a, [inbox, _, all, trash]) = store();
        let many: Vec<_> = (1..9).map(|n| arrived(n, "Bo <bo@b.se>", "Resa", &format!("r{n}"), "r1", "")).collect();
        s.arrived(inbox, &many).unwrap();
        s.arrived(inbox, &[arrived(20, "SJ <sj@b.se>", "Biljett", "b", "", ""), arrived(21, "Eva <eva@b.se>", "Resa hem", "h", "", "")])
            .unwrap();
        // Gmail has it among all the mail too
        s.arrived(all, &[arrived(20, "SJ <sj@b.se>", "Biljett", "b", "", "")]).unwrap();
        s.arrived(trash, &[arrived(6, "SJ <sj@b.se>", "Biljett", "old", "", "")]).unwrap();
        let of = |q: &[&str], n| -> Vec<String> {
            let q: Vec<Query> = q.iter().map(|q| Query::parse(q)).collect();
            s.found(&q, Some(a), n).unwrap().iter().map(|m| m.head.message_id.clone()).collect()
        };
        assert_eq!(of(&["biljett", "resa", ""], 12), ["b", "h", "r8", "r7", "r6"], "each once, and of a long conversation only some");
        assert_eq!(of(&["resa", "biljett"], 2), ["h", "b"], "some of each");
        assert_eq!(of(&["i:papperskorgen biljett"], 5), ["old"]);
        assert!(of(&["", "finns-inte"], 5).is_empty());
    }

    /// The short way to a list gives the same as the long.
    #[test]
    fn two_ways_to_a_list() {
        let (s, a, folders) = store();
        let more = [("Mina utkast".into(), "Utkast".into(), Role::Drafts), ("Kvitton".into(), "Kvitton".into(), Role::Other)];
        s.set_folders(
            a,
            &[("INBOX", Role::Inbox), ("Sent", Role::Sent), ("All", Role::Archive), ("Trash", Role::Trash)]
                .map(|(n, r)| (n.to_string(), n.to_string(), r))
                .into_iter()
                .chain(more)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let drafts = s.folder_of(a, Role::Drafts).unwrap().unwrap();
        let mut n = 7_u32;
        let mut dice = |sides: u32| {
            n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (n >> 16) % sides
        };
        for uid in 1..400 {
            let folder = match dice(9) {
                0..=3 => folders[0],
                4 => folders[1],
                5 => folders[2],
                6 => folders[3],
                _ => drafts,
            };
            let mut m = arrived(uid, &format!("P <p{}@b.se>", dice(6)), "Sak", &uid.to_string(), &format!("t{}", dice(120)), "");
            // Many at the same time
            m.header =
                String::from_utf8(m.header).unwrap().replace(&format!("10:00:{uid:02}"), &format!("10:{:02}:00", dice(50))).into_bytes();
            m.flags = Flags { seen: dice(3) > 0, starred: dice(5) == 0, answered: false };
            s.arrived(folder, &[m]).unwrap();
        }
        let mut found = 0;
        for view in
            [View::Role(Role::Inbox), View::Role(Role::Archive), View::Starred, View::Everywhere, View::Folder(drafts), View::Snoozed]
        {
            for (q, unread, category) in [
                ("", false, None),
                ("", true, None),
                ("", false, Some(Category::Main)),
                ("från:p3", false, None),
                ("i:utkast", false, None),
                ("sak -p2", false, None),
            ] {
                for limit in [1, 7, 40, 500] {
                    let f = Filter { query: Query::parse(q), unread, category, limit, ..Filter::new(view) };
                    let (quick, slow) = (s.list_by(&f, true).unwrap(), s.list_by(&f, false).unwrap());
                    found += quick.len();
                    let of = |v: &[Row]| {
                        v.iter().map(|r| (r.thread, r.date, r.messages.clone(), r.unread, r.subject.clone())).collect::<Vec<_>>()
                    };
                    assert_eq!(of(&quick), of(&slow), "{view:?} {q} {limit}");
                }
            }
        }
        assert!(found > 1000);
    }

    #[test]
    fn files_of_all_the_mail() {
        let (s, a, [inbox, sent, all, trash]) = store();
        let mixed = "Content-Type: multipart/mixed; boundary=x\r\n";
        let get = |uid: u32, who: &str| arrived(uid, who, &format!("nr {uid}"), &uid.to_string(), "", mixed);
        s.arrived(inbox, &[get(1, "Bo <bo@b.se>"), get(2, "Eva Berg <eva@b.se>"), get(3, "Eva Berg <eva@b.se>")]).unwrap();
        // The same at Gmail, one that is thrown away, and one that is sent
        s.arrived(all, &[get(1, "Bo <bo@b.se>")]).unwrap();
        s.arrived(trash, &[get(9, "Bo <bo@b.se>")]).unwrap();
        s.arrived(sent, &[get(4, "jag@exempel.se")]).unwrap();
        let part = |mime: &str, name: &str| {
            format!("--x\r\nContent-Type: {mime}\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\nabc\r\n")
        };
        let raw = |parts: &[String]| format!("{mixed}\r\n--x\r\nContent-Type: text/plain\r\n\r\nHej\r\n{}--x--\r\n", parts.concat());
        let ids: Vec<(i64, u32)> = s.wordless(a, 999, 9).unwrap().into_iter().map(|m| (m.0, m.2)).collect();
        for (id, uid) in ids {
            let parts = match uid {
                1 => {
                    vec![part("application/pdf", "Faktura.pdf"), part("image/png", "bild.png"), part("application/pgp-signature", "s.asc")]
                }
                2 => vec![part("application/octet-stream", "Ägarlista.XLSX"), part("application/zip", "allt.zip")],
                4 => vec![part("text/plain", "skickad.txt")],
                // Too large to be fetched
                _ => continue,
            };
            s.set_body(id, raw(&parts).as_bytes()).unwrap();
        }
        let of = |sort, words: &str, most| -> Vec<String> {
            let v = s.files(Some(a), sort, words, most).unwrap();
            v.into_iter().map(|f| f.file.map_or_else(|| format!("({})", f.subject), |a| a.name)).collect()
        };
        assert_eq!(of(Sort::All, "", 9), ["skickad.txt", "(nr 3)", "Ägarlista.XLSX", "allt.zip", "Faktura.pdf", "bild.png"]);
        assert_eq!(of(Sort::All, "", 2), ["skickad.txt", "(nr 3)"]);
        assert_eq!(of(Sort::Pictures, "", 9), ["bild.png"]);
        assert_eq!(of(Sort::Documents, "", 9), ["skickad.txt", "Ägarlista.XLSX", "Faktura.pdf"]);
        assert_eq!(of(Sort::Others, "", 9), ["allt.zip"]);
        assert_eq!(of(Sort::All, "äGAR eva", 9), ["Ägarlista.XLSX"]);
        let v = s.files(None, Sort::All, "faktura", 9).unwrap();
        assert_eq!((v.len(), v[0].who.email.as_str(), v[0].sent), (1, "bo@b.se", false));
        assert!(s.files(None, Sort::All, "skickad", 9).unwrap()[0].sent && s.files(Some(a + 1), Sort::All, "", 9).unwrap().is_empty());
        let p = s.person(&Address { name: String::new(), email: "Eva@b.se".into() }, 3).unwrap();
        let v_of_eva = p.recent[0].messages[0];
        assert_eq!((p.address.name.as_str(), p.got, p.recent.len(), p.files.len(), p.written), ("Eva Berg", 2, 2, 2, false));
        // One that the user cares about is important, whatever was said before
        let eva = Address { name: String::new(), email: "eva@b.se".into() };
        s.teach("eva@b.se", Category::News).unwrap();
        assert_eq!(s.place_of(v_of_eva).unwrap(), (Category::News, false));
        s.hold_dear(&eva, true).unwrap();
        assert_eq!(s.place_of(v_of_eva).unwrap(), (Category::Main, true));
        let found = |q: &str| s.list(&Filter { query: Query::parse(q), ..Filter::new(View::Everywhere) }).unwrap().len();
        assert_eq!((found("är:favorit"), found("är:favorit bo"), found("-är:favorit från:eva")), (2, 0, 0));
        s.hold_dear(&eva, false).unwrap();
        assert_eq!(s.place_of(v_of_eva).unwrap(), (Category::News, false));
        assert_eq!(s.person(&eva, 1).unwrap().address.name, "Eva Berg");
        // As it is after an older version
        s.c().execute_batch("INSERT INTO unnamed SELECT DISTINCT hash FROM attachments; DELETE FROM attachments;").unwrap();
        assert!(s.name_files().unwrap() && !s.name_files().unwrap());
        // What is in the files is found together with what is in the letter
        assert_eq!((found("skolskjuts"), found("faktura från:bo")), (0, 1));
        let mut n = 0;
        while s.read_papers(|_| Ok("Skolskjuts 412 kr".into())).unwrap() {
            n += 1;
        }
        assert!(n >= 3, "{n}");
        assert_eq!((found("skolskjuts från:bo faktura"), found("skolskjuts från:karin")), (1, 0));
        assert_eq!(of(Sort::All, "", 9).len(), 6);
        s.remove_account(a).unwrap();
        assert_eq!(s.c().query_row("SELECT count(*) FROM attachments", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn more_addresses_of_an_account() {
        let (s, a, _) = store();
        let mut me = s.accounts().unwrap().remove(0);
        let own = me.email.clone();
        me.aliases = format!("info@firma.se; Felix <Felix@firma.se>, skräp, info@firma.se, {own}");
        s.change_account(&me).unwrap();
        let me = s.accounts().unwrap().into_iter().find(|x| x.id == a).unwrap();
        assert_eq!(me.others(), ["info@firma.se", "Felix@firma.se"]);
        assert_eq!((me.address_of("INFO@firma.se").email, me.address_of("vd@firma.se").email), ("info@firma.se".into(), own.clone()));
        let to = |s: &str| Head { to: crate::address::parse_list(s), ..Head::default() };
        assert_eq!(me.reached(&to("bo@b.se, felix@firma.se")), "Felix@firma.se");
        assert_eq!(me.reached(&to(&format!("info@firma.se, {own}"))), "");
    }

    #[test]
    fn files_of_a_draft_outlive_its_message() {
        let (s, a, [inb, ..]) = store();
        let ids = s.arrived(inb, &[arrived(1, "Bo <bo@b.se>", "Fil", "1", "", "")]).unwrap();
        s.set_body(ids[0], b"Subject: Fil\r\n\r\nx").unwrap();
        let name = s.name_of(ids[0]).unwrap();
        let d = Draft { source: name.clone(), body: "x".into(), ..Draft::default() };
        let id = s.save_draft(None, a, &d).unwrap();
        s.gone(inb, &[1]).unwrap();
        s.c().execute(ORPHANS, []).unwrap();
        assert!(s.message(ids[0]).unwrap().is_none() && s.body_named(&name).unwrap().is_some());
        s.drop_draft(id).unwrap();
        assert!(s.body_named(&name).unwrap().is_none());
    }

    #[test]
    fn a_reminder_when_the_server_does_not_say_the_name() {
        let (s, a, [_, sent, ..]) = store();
        let d = Draft { to: "bo@b.se".into(), subject: "Fråga".into(), body: "?".into(), remind: Some(3), ..Draft::default() };
        let b = d.build(&Address::new("", "jag@exempel.se")).unwrap();
        s.send(a, &d, &b, when::now()).unwrap();
        let o = s.take_outgoing(a, when::now()).unwrap().unwrap();
        s.sent(&o, Given::Unknown).unwrap();
        let now = |uid, subject: &str, id: &str| {
            let mut x = arrived(uid, "jag@exempel.se", subject, id, "", "");
            x.header = String::from_utf8(x.header).unwrap().replace("Tue, 22 Dec 2026", "Tue, 22 Dec 2099").into_bytes();
            x.received = when::now();
            x
        };
        let ids = s.arrived(sent, &[now(1, "Annat", "1@ms"), now(2, "Fråga", "2@ms"), now(3, "Fråga", "3@ms")]).unwrap();
        let waits: Vec<bool> = ids.iter().map(|i| s.message(*i).unwrap().unwrap().snoozed.is_some()).collect();
        assert_eq!(waits, [false, true, false]);
    }

    #[test]
    fn newsletters_by_their_sender() {
        let (s, a, [inb, _, all, trash]) = store();
        let list = "List-Unsubscribe: <https://b.se/x>\r\nList-ID: <x.b.se>\r\n";
        let v = [
            arrived(1, "Rea <Rea@B.se>", "Ett", "1", "", list),
            arrived(2, "Rea <Rea@B.se>", "Två", "2", "", list),
            arrived(3, "Blad <blad@c.se>", "Tre", "3", "", list),
            arrived(4, "Eva <eva@d.se>", "Fyra", "4", "", ""),
        ];
        let ids = s.arrived(inb, &v).unwrap();
        s.arrived(all, &v).unwrap();
        s.mark(&ids[2..3], false, true).unwrap();
        s.c().execute("UPDATE messages SET date = ?1 + uid", [when::now() - 1000]).unwrap();
        let got = s.subscriptions().unwrap();
        let said: Vec<_> = got.iter().map(|x| (x.newest.head.from.email.as_str(), x.count, x.unread)).collect();
        assert_eq!(said, [("Rea@B.se", 2, 2), ("blad@c.se", 1, 0)]);
        assert_eq!(got[0].newest.head.subject, "Två");
        // One with a star stays
        s.mark(&ids[..1], true, true).unwrap();
        let undo = s.move_to(&s.letters_from(a, "Rea@B.se").unwrap(), Role::Trash, 6).unwrap();
        let here = |f: i64| s.c().query_row("SELECT COUNT(*) FROM messages WHERE folder = ?1", [f], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!((here(inb), here(trash)), (3, 1));
        assert_eq!(s.subscriptions().unwrap()[0].count, 1);
        s.undo(&undo).unwrap();
        assert_eq!((here(inb), here(all), here(trash)), (4, 4, 0));
    }

    #[test]
    fn only_the_last_newsletter() {
        let (s, a, [inb, .., trash]) = store();
        let get = |uid: u32, more: &str| {
            let list = "List-Unsubscribe: <https://b.se/x>\r\nList-ID: <x.b.se>\r\n";
            let mut x = arrived(uid, "Rea <Rea@B.se>", &format!("nr {uid}"), &uid.to_string(), "", &format!("{list}{more}"));
            x.header = String::from_utf8(x.header).unwrap().replace(" 2026 ", &format!(" {} ", 2000 + uid)).into_bytes();
            x
        };
        let there = |f: i64| -> Vec<u32> {
            let c = s.c();
            let mut q = c.prepare("SELECT head FROM messages WHERE folder = ?1 ORDER BY date").unwrap();
            let v = q.query_map([f], |r| r.get::<_, String>(0)).unwrap();
            v.map(|h| h.unwrap().split("nr ").nth(1).unwrap().split('"').next().unwrap().parse().unwrap()).collect()
        };
        let ids = s.arrived(inb, &[get(1, ""), get(2, ""), get(3, "")]).unwrap();
        s.mark(&ids[..1], true, true).unwrap();
        s.keep_only_last("Rea@B.se", true).unwrap();
        assert!(s.subscriptions().unwrap().iter().all(|x| x.only_last));
        let undo = s.throw_older(a, "rea@b.se", 6).unwrap();
        assert_eq!((there(inb), there(trash)), (vec![1, 3], vec![2]));
        s.undo(&undo).unwrap();
        assert_eq!(there(inb), [1, 2, 3]);
        // One in its name does nothing, and an older one that comes late is
        // not the last
        s.arrived(inb, &[get(9, "Authentication-Results: mx.google.com; dmarc=fail header.from=b.se\r\n")]).unwrap();
        assert_eq!(there(inb), [1, 2, 3, 9]);
        s.arrived(inb, &[get(5, ""), get(4, "")]).unwrap();
        assert_eq!((there(inb), there(trash)), (vec![1, 5, 9], vec![2, 3, 4]));
        // One that is put back from the archive on the phone is wanted there
        s.arrived(inb, &[get(7, "")]).unwrap();
        let archive = s.folder_of(a, Role::Archive).unwrap().unwrap();
        s.arrived(archive, &[get(7, "")]).unwrap();
        s.gone(inb, &[7]).unwrap();
        s.arrived(inb, &[get(8, "")]).unwrap();
        s.arrived(inb, &[get(7, "")]).unwrap();
        assert_eq!(there(inb), [1, 7, 8, 9]);
        s.keep_only_last("rea@b.se", false).unwrap();
        s.arrived(inb, &[get(6, "")]).unwrap();
        assert_eq!(there(inb), [1, 6, 7, 8, 9]);
    }

    #[test]
    fn encrypted_on_disk() {
        let d = tempfile::tempdir().unwrap();
        let (p, key) = (d.path().join("a/mail.db"), "ab".repeat(32));
        let (s, _) = Store::open(&p, &key).unwrap();
        s.add_account(Provider::Google, "hemligadress@exempel.se", "x").unwrap();
        s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(s);
        let raw = std::fs::read(&p).unwrap();
        assert!(raw.len() > 4096 && !raw.starts_with(b"SQLite") && !raw.windows(12).any(|w| w == b"hemligadress"));
        let (s, aside) = Store::open(&p, &key).unwrap();
        assert!(s.accounts().unwrap().len() == 1 && aside == Opened::Whole);
        drop(s);
        // With another key nothing is lost, only put aside
        let (s, aside) = Store::open(&p, &"cd".repeat(32)).unwrap();
        assert!(s.accounts().unwrap().is_empty() && aside == Opened::Locked);
        assert!(std::fs::read_dir(p.parent().unwrap()).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().contains("locked")));
    }

    #[test]
    fn mended_when_it_is_damaged() {
        let d = tempfile::tempdir().unwrap();
        let (p, key) = (d.path().join("mail.db"), "ab".repeat(32));
        let (s, _) = Store::open(&p, &key).unwrap();
        let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
        s.change_account(&Account { signature: "Hälsningar".into(), ..s.accounts().unwrap().remove(0) }).unwrap();
        let names = [("INBOX", Role::Inbox), ("Kvitton", Role::Other)].map(|(n, r)| (n.to_string(), n.to_string(), r));
        s.set_folders(a, &names).unwrap();
        let (inb, own) = (s.folder_of(a, Role::Inbox).unwrap().unwrap(), s.folder_of(a, Role::Other).unwrap().unwrap());
        s.validity(inb, 7).unwrap();
        let ids = s.arrived(inb, &(1..400).map(|i| arrived(i, "Bo <bo@b.se>", "Hej", &i.to_string(), "", "")).collect::<Vec<_>>()).unwrap();
        s.set_body(ids[0], b"Subject: Hej\r\n\r\nfil").unwrap();
        let source = s.name_of(ids[0]).unwrap();
        s.save_draft(None, a, &Draft { body: "Mitt utkast".into(), source: source.clone(), ..Draft::default() }).unwrap();
        let waits = Draft { to: "bo@b.se".into(), body: "skickas".into(), ..Draft::default() };
        s.send(a, &waits, &waits.build(&Address::new("", "jag@exempel.se")).unwrap(), when::now() + 99_999).unwrap();
        s.save_group("Familjen", &[Address::new("Bo", "bo@b.se")]).unwrap();
        s.c().execute("INSERT INTO rules VALUES(?1, 'bo@b.se', ?2, 0)", [a, own]).unwrap();
        s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(s);
        let good = std::fs::read(&p).unwrap();
        let kept = |s: &Store| {
            let count = |t: &str| s.c().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap();
            assert_eq!(["messages", "folders", "drafts", "outbox", "groups", "rules", "bodies"].map(count), [0, 2, 1, 1, 1, 1, 1]);
            assert_eq!(s.accounts().unwrap()[0].signature, "Hälsningar");
            assert!(s.body_named(&source).unwrap().is_some() && s.floor(inb).unwrap() == 0);
            // And it goes on as before
            s.arrived(inb, &[arrived(1, "Eva <eva@b.se>", "Hej", "1", "", "")]).unwrap();
            assert_eq!(inbox(s).len(), 1);
            assert!(s.save_draft(None, a, &Draft::default()).unwrap() > 1_000_000);
        };
        // It was seen while it was used
        std::fs::write(p.with_extension("damaged-mark"), "").unwrap();
        let (s, how) = Store::open(&p, &key).unwrap();
        assert_eq!(how, Opened::Mended);
        kept(&s);
        drop(s);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "nothing is left behind");
        assert_eq!(Store::open(&p, &key).unwrap().1, Opened::Whole);
        // Wherever it is damaged it can be opened
        let mut mended = 0;
        for page in 1..good.len() / 4096 {
            let mut bad = good.clone();
            bad[page * 4096 + 100..page * 4096 + 120].fill(0x55);
            std::fs::write(&p, &bad).unwrap();
            let (s, how) = Store::open(&p, &key).unwrap();
            assert_ne!(how, Opened::Locked, "{page}");
            mended += usize::from(how == Opened::Mended);
            s.save_group("Nya", &[]).ok();
        }
        assert!(mended > 0);
    }

    /// As when `mended_when_it_is_damaged`, with an account, a draft, what
    /// waits to be sent and a group; and the first page of each table.
    fn to_damage(p: &Path, key: &str) -> std::collections::HashMap<String, usize> {
        let (s, _) = Store::open(p, key).unwrap();
        let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
        s.save_draft(None, a, &Draft { body: "Mitt utkast".into(), ..Draft::default() }).unwrap();
        let waits = Draft { to: "bo@b.se".into(), body: "skickas".into(), ..Draft::default() };
        s.send(a, &waits, &waits.build(&Address::new("", "jag@exempel.se")).unwrap(), when::now() + 99_999).unwrap();
        s.save_group("Familjen", &[Address::new("Bo", "bo@b.se")]).unwrap();
        s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        let c = s.c();
        let mut q = c.prepare("SELECT name, rootpage FROM sqlite_master WHERE type = 'table' AND rootpage > 0").unwrap();
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize))).unwrap();
        v.map(Result::unwrap).collect()
    }

    fn damage(p: &Path, page: usize) {
        let mut b = std::fs::read(p).unwrap();
        b[(page - 1) * 4096 + 100..(page - 1) * 4096 + 120].fill(0x55);
        std::fs::write(p, b).unwrap();
        std::fs::write(p.with_extension("damaged-mark"), "").unwrap();
    }

    fn has(s: &Store) -> [i64; 4] {
        ["accounts", "drafts", "outbox", "groups"]
            .map(|t| s.c().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap())
    }

    fn beside(d: &Path) -> Vec<String> {
        let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|f| f.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn only_what_is_damaged_is_lost() {
        let key = "ab".repeat(32);
        for table in ["accounts", "folders", "senders", "searches", "numbers", "drafts", "outbox", "groups", "bodies", "messages", "ops"] {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("mail.db");
            let page = to_damage(&p, &key)[table];
            damage(&p, page);
            // It has not been used for long, and is kept from now on
            let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(long_ago).unwrap();
            let (s, how) = Store::open(&p, &key).unwrap();
            let want = match table {
                // What waits is a draft, until there is an account
                "accounts" => [0, 2, 0, 1],
                "drafts" => [1, 0, 1, 1],
                "outbox" => [1, 1, 0, 1],
                "groups" => [1, 1, 1, 0],
                _ => [1, 1, 1, 1],
            };
            assert_eq!((how, has(&s)), (Opened::Mended, want), "{table}");
            let left = beside(d.path());
            let kept = ["accounts", "folders", "senders", "searches", "numbers", "drafts", "outbox", "groups", "bodies"].contains(&table);
            assert_eq!(left.iter().filter(|f| f.starts_with("mail.damaged-")).count(), usize::from(kept), "{table}: {left:?}");
            if table == "accounts" {
                let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
                assert_eq!(s.drafts().unwrap().len(), 2);
                s.remove_account(a).unwrap();
                assert!(!beside(d.path()).iter().any(|f| f.starts_with("mail.damaged")), "gone with the account");
            }
        }
    }

    #[test]
    fn mended_whenever_it_is_stopped() {
        let key = "ab".repeat(32);
        // How far it had come: the old one is moved; also what belongs to it;
        // and the new one has taken its place
        for step in 1..=3 {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("mail.db");
            to_damage(&p, &key);
            std::fs::copy(&p, p.with_extension("mended")).unwrap();
            let old = p.with_extension(format!("damaged-{}", when::now()));
            std::fs::rename(&p, &old).unwrap();
            std::fs::write(p.with_extension("damaged-mark"), "").unwrap();
            std::fs::write(d.path().join(if step == 1 { "mail.db-wal".into() } else { beside(d.path())[0].clone() + "-wal" }), "gammalt")
                .unwrap();
            if step == 3 {
                std::fs::rename(p.with_extension("mended"), &p).unwrap();
            }
            for _ in 0..2 {
                let (s, _) = Store::open(&p, &key).unwrap();
                assert_eq!(has(&s), [1, 1, 1, 1], "{step}");
            }
            // And one that nobody has marked, with a damage in what is read first
            if step == 1 {
                let page = {
                    let (s, _) = Store::open(&p, &key).unwrap();
                    s.c().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
                    s.c().query_row("SELECT rootpage FROM sqlite_master WHERE name = 'by_time'", [], |r| r.get::<_, i64>(0)).unwrap()
                };
                damage(&p, page as usize);
                std::fs::remove_file(p.with_extension("damaged-mark")).unwrap();
                let (s, how) = Store::open(&p, &key).unwrap();
                assert_eq!((how, has(&s)), (Opened::Mended, [1, 1, 1, 1]));
            }
            assert!(old.exists() && !p.with_extension("mended").exists() && !p.with_extension("damaged-mark").exists(), "{step}");
        }
        // Another program that has the file is waited for, and then said
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("mail.db");
        to_damage(&p, &key);
        std::fs::write(p.with_extension("damaged-mark"), "").unwrap();
        let c = Connection::open(&p).unwrap();
        c.execute_batch(&format!(
            "PRAGMA key = \"x'{key}'\"; PRAGMA locking_mode = EXCLUSIVE; BEGIN IMMEDIATE; CREATE TABLE zz(a); COMMIT;"
        ))
        .unwrap();
        assert!(Store::open(&p, &key).is_err());
        assert!(!beside(d.path()).iter().any(|f| f.starts_with("mail.damaged-1")));
        drop(c);
        assert_eq!(has(&Store::open(&p, &key).unwrap().0), [1, 1, 1, 1]);
        // Only the last few are kept
        for n in 1..6 {
            std::fs::write(p.with_extension(format!("damaged-{}", when::now() + n)), "").unwrap();
        }
        std::fs::write(p.with_extension("damaged-5"), "").unwrap();
        drop(Store::open(&p, &key).unwrap());
        assert_eq!(beside(d.path()).iter().filter(|f| f.starts_with("mail.damaged-")).count(), 3);
    }

    #[test]
    fn conversations() {
        let (s, _, [inb, sent, all, _]) = store();
        let new = s
            .arrived(inb, &[arrived(1, "Anna Ek <anna@b.se>", "Möte", "1", "", ""), arrived(2, "Bo <bo@b.se>", "Annat", "2", "", "")])
            .unwrap();
        assert_eq!(new.len(), 2);
        // Seen again, or in another folder: not new
        assert!(s.arrived(inb, &[arrived(1, "Anna Ek <anna@b.se>", "Möte", "1", "", "")]).unwrap().is_empty());
        assert!(s.arrived(all, &[arrived(1, "Anna Ek <anna@b.se>", "Möte", "1", "", "")]).unwrap().is_empty());
        s.arrived(sent, &[arrived(5, "jag@exempel.se", "Re: Möte", "3", "<1>", "")]).unwrap();
        let v = inbox(&s);
        assert_eq!(v.len(), 2);
        let m = v.iter().find(|r| r.subject == "Möte").unwrap();
        assert_eq!((m.count, m.people.as_str(), m.answered, m.unread), (2, tr("Anna, jag", "Anna, me"), true, true));
        assert_eq!(s.thread(m.thread).unwrap().iter().map(|m| m.role).collect::<Vec<_>>(), [Role::Inbox, Role::Sent]);
        // One that answers both ties them together
        s.arrived(inb, &[arrived(9, "Bo <bo@b.se>", "Re: Möte", "4", "<1> <2>", "")]).unwrap();
        assert_eq!((inbox(&s).len(), inbox(&s)[0].count), (1, 4));
        // Among what is sent it is told what the user wrote, though it has been
        // answered. At Gmail it may be seen among all the mail first
        s.arrived(all, &[arrived(6, "jag@exempel.se", "Re: Möte", "5", "<1>", "")]).unwrap();
        s.arrived(sent, &[arrived(6, "jag@exempel.se", "Re: Möte", "5", "<1>", "")]).unwrap();
        for m in s.thread(m.thread).unwrap() {
            s.set_body(m.id, format!("From: a@b.se\r\n\r\nsagt i {:?}", m.role).as_bytes()).unwrap();
        }
        let v = s.list(&Filter::new(View::Role(Role::Sent))).unwrap();
        assert_eq!((v.len(), v[0].preview.as_str(), v[0].count), (1, "sagt i Sent", 5));
        let v = inbox(&s);
        assert_eq!((v[0].preview.as_str(), v[0].people.as_str()), ("sagt i Inbox", tr("Anna, Bo, jag", "Anna, Bo, me")));
        // An answer that is thrown away is an answer
        let v = s.thread(m.thread).unwrap();
        let of = |id: &str| v.iter().find(|m| m.head.message_id == id).unwrap();
        assert!(s.answered(of("5")).unwrap());
        s.move_to(&[of("4").id], Role::Trash, 0).unwrap();
        assert!(s.answered(of("5")).unwrap() && !s.answered(&Message { thread: 999, ..of("5").clone() }).unwrap());
    }

    #[test]
    fn done_here_at_once_and_there_later() {
        let (s, a, [inb, _, all, trash]) = store();
        s.arrived(inb, &[arrived(1, "Anna <anna@b.se>", "Ett", "1", "", "")]).unwrap();
        let ids = inbox(&s)[0].messages.clone();
        s.mark(&ids, false, true).unwrap();
        s.mark(&ids, false, true).unwrap();
        assert_eq!(s.waiting(a, when::now()).unwrap().len(), 1);
        // The server does not know yet, and is not believed
        assert_eq!(s.flags_now(inb, &[(1, Flags::default())]).unwrap(), 0);
        let w = &s.waiting(a, when::now()).unwrap()[0];
        s.done(w.id).unwrap();
        assert_eq!(s.flags_now(inb, &[(1, Flags::default())]).unwrap(), 1);
        // Archived and taken back
        let undo = s.move_to(&ids, Role::Archive, 10).unwrap();
        assert!(inbox(&s).is_empty() && s.waiting(a, when::now()).unwrap().is_empty());
        assert!(s.next_op(a).unwrap().unwrap() > when::now());
        // A star in the meantime waits for it, as it is not there yet
        s.mark(&ids, true, true).unwrap();
        assert!(s.waiting(a, when::now()).unwrap().is_empty() && s.next_op(a).unwrap().unwrap() > when::now());
        s.undo(&undo).unwrap();
        s.done(s.waiting(a, when::now()).unwrap()[0].id).unwrap();
        assert_eq!((inbox(&s).len(), s.uids(inb).unwrap()[0].0), (1, 1));
        // Archived for real: its number there comes with the next look
        s.move_to(&ids, Role::Archive, 0).unwrap();
        let w = s.waiting(a, when::now()).unwrap();
        assert!(matches!(&w[0].op, Op::Move { from, uid: Some(1), to, message_id, .. } if (*from, *to) == (inb, all) && message_id == "1"));
        s.done(w[0].id).unwrap();
        assert!(s.arrived(all, &[arrived(1, "Anna <anna@b.se>", "Ett", "1", "", "")]).unwrap().is_empty());
        assert_eq!(s.uids(all).unwrap().len(), 1);
        // Too late to take back, so it is moved again
        s.undo(&undo).unwrap();
        assert_eq!(inbox(&s).len(), 1);
        // Nothing is deleted for good but from the trash
        s.delete(&ids).unwrap();
        assert_eq!(inbox(&s).len(), 1);
        s.move_to(&ids, Role::Trash, 0).unwrap();
        s.delete(&ids).unwrap();
        assert!(s.list(&Filter::new(View::Folder(trash))).unwrap().is_empty());
        assert!(s.waiting(a, when::now()).unwrap().iter().any(|w| matches!(w.op, Op::Delete { .. })));
        assert!(s.move_to(&[1], Role::Junk, 0).unwrap().is_empty());
    }

    #[test]
    fn what_does_not_go_comes_back() {
        let (s, a, [inb, ..]) = store();
        s.arrived(inb, &[arrived(7, "Anna <anna@b.se>", "Ett", "1", "", "")]).unwrap();
        s.move_to(&inbox(&s)[0].messages, Role::Archive, 0).unwrap();
        let w = s.waiting(a, when::now()).unwrap().remove(0);
        let given_up: Vec<bool> = (0..4).map(|_| s.failed(&w).unwrap()).collect();
        assert_eq!((given_up, s.uids(inb).unwrap()[0].0), (vec![false, false, false, true], 7));
    }

    #[test]
    fn words_are_found() {
        let (s, a, [inb, ..]) = store();
        let ids = s
            .arrived(inb, &[arrived(1, "Anna Ek <anna@b.se>", "Räksmörgås", "1", "", ""), arrived(2, "Bo <bo@b.se>", "Annat", "2", "", "")])
            .unwrap();
        s.set_body(ids[1], b"From: Bo <bo@b.se>\r\n\r\nVi ses p\xc3\xa5 stationen klockan tre.").unwrap();
        let find = |q: &str| {
            s.list(&Filter { query: Query::parse(q), ..Filter::new(View::Everywhere) })
                .unwrap()
                .into_iter()
                .map(|r| r.subject)
                .collect::<Vec<_>>()
        };
        assert_eq!(find("räksmör"), ["Räksmörgås"]);
        // In a conversation it is told where, unless it is in the last of it
        let more = [arrived(3, "Eva <e@b.se>", "Resan", "3", "", ""), arrived(4, "Bo <bo@b.se>", "Re: Resan", "4", "<3>", "")];
        let more = s.arrived(inb, &more).unwrap();
        let hit = |q: &str| s.list(&Filter { query: Query::parse(q), ..Filter::new(View::Everywhere) }).unwrap()[0].hit;
        let whole = s.list(&Filter::new(View::Everywhere)).unwrap();
        assert!(whole.len() == 3 && whole.iter().all(|r| r.hit.is_none()), "{whole:?}");
        assert_eq!((hit("från:eva"), hit("resan från:bo")), (Some(more[0]), None));
        // The newest of those that were found, and the copy that is shown
        let all = s.folder_of(a, Role::Archive).unwrap().unwrap();
        let letter = |uid: u32, who: &str, id: &str| {
            let mut l = arrived(uid, who, "Re: Tåget", &format!("t{id}"), "<t0>", "");
            l.header = String::from_utf8(l.header).unwrap().replace("10:00:", &format!("1{id}:00:")).into_bytes();
            l
        };
        let thread = [letter(5, "Cia <c@b.se>", "1"), letter(6, "Cia <c@b.se>", "2"), letter(7, "Dan <d@b.se>", "3")];
        s.arrived(all, &thread).unwrap();
        s.arrived(inb, &thread).unwrap();
        let shown =
            s.thread(s.list(&Filter { query: Query::parse("från:cia"), ..Filter::new(View::Everywhere) }).unwrap()[0].thread).unwrap();
        assert_eq!((shown.len(), hit("från:cia")), (3, Some(shown[1].id)));
        assert!(find("raksmorgas").is_empty() && find("***").is_empty());
        assert_eq!(find("STATION"), ["Annat"]);
        assert_eq!(find("från:anna"), ["Räksmörgås"]);
        assert_eq!(find("från:anna@b.se is:unread"), ["Räksmörgås"]);
        assert!(find("räksmörgås -från:anna").is_empty() && find("i:skickat räksmörgås").is_empty() && find("större:9M").is_empty());
        assert_eq!(find("räksmörgås -från:bo i:inkorgen"), ["Räksmörgås"]);
        assert!(find("från:bo räksmörgås").is_empty() && find("har:bilaga").is_empty());
        assert_eq!(find("\"stationen klockan\" efter:2026-01-01"), ["Annat"]);
        assert!(inbox(&s).iter().any(|r| r.preview == "Vi ses på stationen klockan tre."));
        s.gone(inb, &[2]).unwrap();
        assert!(find("station").is_empty() && s.body(ids[1]).unwrap().is_none());
    }

    #[test]
    fn what_is_on_its_way_out_does_not_come_back() {
        let (s, a, [inb, _, all, trash]) = store();
        s.validity(inb, 7).unwrap();
        let v = [arrived(1, "eva@b.se", "Ett", "1", "", ""), arrived(2, "bo@b.se", "Två", "2", "", "")];
        let ids = s.arrived(inb, &v).unwrap();
        let undo = s.move_to(&ids[..1], Role::Archive, 6).unwrap();
        // The server has both until then
        assert!(s.arrived(inb, &v[..1]).unwrap().is_empty() && s.leaving(inb).unwrap() == HashSet::from([1]));
        assert_eq!((inbox(&s).len(), s.leaving(all).unwrap().len()), (1, 0));
        s.undo(&undo).unwrap();
        assert_eq!((inbox(&s).len(), s.message(ids[0]).unwrap().unwrap().uid), (2, Some(1)));
        // The server counts anew, and the number is that of another by then
        let undo = s.move_to(&ids[..1], Role::Archive, 6).unwrap();
        s.validity(inb, 8).unwrap();
        let other = s.arrived(inb, &[arrived(1, "bosse@b.se", "En annan", "3", "", "")]).unwrap();
        assert_eq!(other.len(), 1);
        s.undo(&undo).unwrap();
        assert_eq!(s.message(ids[0]).unwrap().unwrap().uid, None);
        assert_eq!(s.message(other[0]).unwrap().unwrap().uid, Some(1));
        // The same when the server will not
        s.move_to(&ids[..1], Role::Trash, 0).unwrap();
        s.validity(inb, 9).unwrap();
        let other = s.arrived(inb, &[arrived(1, "bosse@b.se", "En tredje", "4", "", "")]).unwrap();
        s.c().execute("UPDATE ops SET op = json_set(op, '$.Move.uid', 1)", []).unwrap();
        let w = s.waiting(a, when::now()).unwrap().remove(0);
        for _ in 0..4 {
            s.failed(&w).unwrap();
        }
        let m = s.message(ids[0]).unwrap().unwrap();
        assert!(m.folder == inb && m.uid.is_none() && s.message(other[0]).unwrap().is_some() && trash != inb);
    }

    #[test]
    fn the_last_mark_counts() {
        let (s, a, [inb, ..]) = store();
        let ids = s.arrived(inb, &[arrived(1, "eva@b.se", "Ett", "1", "", "")]).unwrap();
        s.mark(&ids, true, true).unwrap();
        s.mark(&ids, false, true).unwrap();
        s.failed(&s.waiting(a, when::now()).unwrap()[0]).unwrap();
        s.mark(&ids, true, false).unwrap();
        let left: Vec<Op> = s.waiting(a, i64::MAX).unwrap().into_iter().map(|w| w.op).collect();
        let mark = |star, on| Op::Flag { message: ids[0], star, on };
        assert_eq!(left, [mark(false, true), mark(true, false)]);
    }

    #[test]
    fn blocking_moves_only_what_came_from_there() {
        let (s, a, [inb, sent, ..]) = store();
        let own = ["jag@exempel.se".to_string()];
        let asked = s.arrived(sent, &[arrived(1, "jag@exempel.se", "Fråga", "1", "", "")]).unwrap();
        let t = s.message(asked[0]).unwrap().unwrap().thread;
        assert_eq!(s.sender_in(t, &own).unwrap(), None);
        let v = [arrived(2, "anna@b.se", "Re: Fråga", "2", "<1>", ""), arrived(3, "bo@b.se", "Re: Fråga", "3", "<1>", "")];
        let ids = s.arrived(inb, &v).unwrap();
        assert_eq!(s.sender_in(t, &own).unwrap().as_deref(), Some("bo@b.se"));
        // There is no folder for spam: it is blocked all the same
        let every = [asked[0], ids[0], ids[1]];
        assert_eq!(s.block_sender("bo@b.se", &every, 0).unwrap(), (true, vec![]));
        assert_eq!(s.blocked().unwrap().len(), 1);
        let names = [("INBOX", Role::Inbox), ("Sent", Role::Sent), ("All", Role::Archive), ("Trash", Role::Trash), ("S", Role::Junk)];
        s.set_folders(a, &names.map(|(n, r)| (n.to_string(), n.to_string(), r))).unwrap();
        assert_eq!(s.block_sender("bo@b.se", &every, 0).unwrap().1.len(), 1);
        let at = every.map(|id| s.message(id).unwrap().unwrap().role);
        assert_eq!(at, [Role::Sent, Role::Inbox, Role::Junk]);
        assert!(s.move_to(&asked, Role::Junk, 0).unwrap().is_empty());
    }

    #[test]
    fn a_mute_does_not_spread() {
        let (s, _, [inb, ..]) = store();
        let ids = s.arrived(inb, &[arrived(1, "a@b.se", "L", "l", "", ""), arrived(2, "chef@b.se", "V", "v", "", "")]).unwrap();
        s.mute(&ids[..1], true).unwrap();
        assert!(s.is_muted(s.message(ids[0]).unwrap().unwrap().thread).unwrap());
        s.arrived(inb, &[arrived(3, "a@b.se", "Re", "3", "<l> <v>", "")]).unwrap();
        assert_eq!(s.arrived(inb, &[arrived(4, "chef@b.se", "Re: V", "4", "<v>", "")]).unwrap().len(), 1);
        assert!(!s.is_muted(s.message(ids[0]).unwrap().unwrap().thread).unwrap());
    }

    #[test]
    fn new_also_when_all_the_mail_was_looked_at_first() {
        let (s, _, [inb, _, all, trash]) = store();
        let v = [arrived(1, "eva@b.se", "Ett", "1", "", "")];
        assert_eq!(s.arrived(all, &v).unwrap().len(), 1);
        assert_eq!(s.arrived(inb, &v).unwrap().len(), 1);
        let v = [arrived(2, "eva@b.se", "Två", "2", "", "")];
        s.arrived(trash, &v).unwrap();
        assert!(s.arrived(inb, &v).unwrap().is_empty());
    }

    #[test]
    fn answered_before_the_copy_came() {
        let (s, a, [inb, sent, ..]) = store();
        let d = Draft { to: "eva@b.se".into(), body: "?".into(), remind: Some(1), ..Draft::default() };
        for (n, auto, waits) in [(1, "", false), (2, "Auto-Submitted: auto-replied\r\n", true)] {
            s.send(a, &d, &d.build(&Address::new("Jag", "jag@exempel.se")).unwrap(), 0).unwrap();
            // The server has put its own id on it
            let id = format!("{n}@outlook.com");
            s.sent(&s.outbox().unwrap()[0], Given::New(id.clone())).unwrap();
            s.arrived(inb, &[arrived(20 + n, "eva@b.se", "Re", &format!("svar{n}"), &format!("<{id}>"), auto)]).unwrap();
            let ids = s.arrived(sent, &[arrived(n, "jag@exempel.se", "Fråga", &id, "", "")]).unwrap();
            assert_eq!(s.message(ids[0]).unwrap().unwrap().snoozed.is_some(), waits, "{n}");
        }
    }

    #[test]
    fn drafts_from_elsewhere() {
        let (s, a, f) = store();
        let names = [("INBOX", Role::Inbox), ("Sent", Role::Sent), ("All", Role::Archive), ("Trash", Role::Trash), ("D", Role::Drafts)];
        s.set_folders(a, &names.map(|(n, r)| (n.to_string(), n.to_string(), r))).unwrap();
        let there = s.folder_of(a, Role::Drafts).unwrap().unwrap();
        let hidden = "Bcc: Eva <eva@b.se>\r\n";
        let all = [arrived(1, "jag@exempel.se", "Ett", "1", "<q@b.se> <r@b.se>", hidden), arrived(2, "jag@exempel.se", "Två", "2", "", "")];
        let ids = s.arrived(there, &all).unwrap();
        assert!(ids.len() == 2 && inbox(&s).is_empty());
        let left = || s.drafts().unwrap().iter().map(|d| (d.draft.subject.clone(), d.elsewhere)).collect::<Vec<_>>();
        assert_eq!((left().len(), s.counts().unwrap().drafts), (2, 2));
        assert!(s.draft_from(ids[0]).unwrap().is_none());
        for (id, l) in ids.iter().zip(&all) {
            let raw = [&l.header[..], b"Hej **du**\r\n\r\n> Hopp\r\n"].concat();
            s.set_body(*id, &raw).unwrap();
        }
        let d = s.draft_from(ids[0]).unwrap().unwrap();
        assert_eq!((d.to.as_str(), d.bcc.as_str(), d.answers.as_str()), ("jag@exempel.se", "Eva <eva@b.se>", "r@b.se"));
        assert!(d.refs == ["q@b.se"] && d.body.starts_with("Hej **du**") && d.body.contains("> Hopp"), "{d:?}");
        // Gone on with here, it is there once, and is thrown away with it
        let kept = s.save_draft(None, a, &d).unwrap();
        assert_eq!(left(), [("Ett".to_string(), false), ("Två".to_string(), true)]);
        s.drop_draft(kept).unwrap();
        assert_eq!(left().len(), 2);
        assert_eq!(s.trash_copy(&d.copy).unwrap().len(), 1);
        assert_eq!(left(), [("Två".to_string(), true)]);
        assert_eq!(s.message(ids[0]).unwrap().unwrap().folder, f[3]);
        // The same when it has been sent, and not before
        let d = Draft { to: "bo@b.se".into(), ..s.draft_from(ids[1]).unwrap().unwrap() };
        s.send(a, &d, &d.build(&Address::new("Jag", "jag@exempel.se")).unwrap(), 0).unwrap();
        assert!(left().is_empty() && s.message(ids[1]).unwrap().unwrap().folder == there);
        s.sent(&s.outbox().unwrap()[0], Given::Same).unwrap();
        assert!(left().is_empty() && s.message(ids[1]).unwrap().unwrap().folder == f[3]);
        assert!(s.trash_copy("").unwrap().is_empty());
    }

    #[test]
    fn kinds_can_be_taught() {
        let (s, _, [inb, sent, ..]) = store();
        let list = "List-Unsubscribe: <https://b.se/x>\r\n";
        s.arrived(
            inb,
            &[arrived(1, "Butik <hej@butik.se>", "Rea", "1", "", list), arrived(2, "Klubb <info@klubb.se>", "Nytt", "2", "", list)],
        )
        .unwrap();
        let of = |k| s.list(&Filter { category: Some(k), ..Filter::new(View::Role(Role::Inbox)) }).unwrap().len();
        assert_eq!((of(Category::Main), of(Category::News), s.counts().unwrap().categories), (0, 2, [0, 0, 2]));
        s.teach("Info@klubb.se", Category::Main).unwrap();
        // One that the user writes to is a person
        let mut to = arrived(3, "jag@exempel.se", "Hej", "3", "", "");
        to.header = b"From: jag@exempel.se\r\nTo: Butik <hej@butik.se>\r\nMessage-ID: <3>\r\n\r\n".to_vec();
        s.arrived(sent, &[to]).unwrap();
        assert_eq!((of(Category::Main), of(Category::News)), (2, 0));
        assert_eq!(s.people("but", 5).unwrap()[0].email, "hej@butik.se");
        assert!(s.people("%", 5).unwrap().is_empty());
        let m = s.thread(inbox(&s)[0].thread).unwrap().remove(0);
        let k = s.known(&m).unwrap();
        assert!(k.domains == ["butik.se"] && (k.written_to || k.first_time));
    }

    #[test]
    fn put_off_and_back() {
        let (s, _, [inb, ..]) = store();
        s.arrived(inb, &[arrived(1, "a@b.se", "Ett", "1", "", ""), arrived(2, "a@b.se", "Två", "2", "", "")]).unwrap();
        let one = inbox(&s)[1].clone();
        let t = when::now() + 100;
        s.snooze(&one.messages, Some(t)).unwrap();
        assert_eq!((inbox(&s).len(), s.counts().unwrap().snoozed, s.list(&Filter::new(View::Snoozed)).unwrap().len()), (1, 1, 1));
        assert!(s.wake(t - 1).unwrap().is_empty());
        assert_eq!(s.wake(t).unwrap(), one.messages);
        assert_eq!(inbox(&s)[0].subject, "Ett");
    }

    #[test]
    fn a_draft_that_cannot_go_or_is_changed_there_too() {
        let (s, a, _) = store();
        s.set_folders(a, &[("INBOX", Role::Inbox), ("D", Role::Drafts)].map(|(n, r)| (n.into(), n.into(), r))).unwrap();
        let there = s.folder_of(a, Role::Drafts).unwrap().unwrap();
        let on_it = |uid, id: &str, size| {
            let mut x = arrived(uid, "jag@exempel.se", "", id, "", "");
            x.size = size;
            s.arrived(there, &[x]).unwrap();
            s.drafts_seen(there).unwrap()
        };
        let d = |s: &str| Draft { body: s.into(), ..Draft::default() };
        let id = s.save_draft(None, a, &d("ett")).unwrap();
        s.draft_goes(id, "m1").unwrap();
        // The line may break now: the next try is not the first thing that is done
        assert!(s.next_draft(a).unwrap().unwrap() > when::now() + AGAIN - 5);
        s.draft_went(id, a, &d("ett"), "m1").unwrap();
        assert_eq!((on_it(7, "m1", 100), s.next_draft(a).unwrap()), (0, None));
        // More is written, which cannot go there, and the one there is thrown away
        s.save_draft(Some(id), a, &d("två")).unwrap();
        let tried = s.draft_due(a, when::now() + QUIET + 1).unwrap().unwrap().1;
        s.draft_waits(id, &tried, None).unwrap();
        assert!(s.next_draft(a).unwrap().is_none() && !s.put_down(id).unwrap());
        s.gone(there, &[7]).unwrap();
        assert_eq!((s.drafts_seen(there).unwrap(), s.drafts().unwrap()[0].draft.body.as_str()), (0, "två"));
        // What is written while it is tried is not forgotten
        s.save_draft(Some(id), a, &d("tre")).unwrap();
        s.draft_waits(id, &tried, None).unwrap();
        assert!(s.next_draft(a).unwrap().is_some());
        // Both are kept when both have been changed, with the same id
        assert_eq!(on_it(7, "m1", 100), 0);
        assert_eq!(s.drafts().unwrap().len(), 1);
        s.gone(there, &[7]).unwrap();
        assert_eq!(on_it(7, "m1", 120), 0);
        assert_eq!(s.drafts().unwrap().len(), 2);
        // Changed only there, the one there counts
        let id = s.save_draft(None, a, &d("fyra")).unwrap();
        s.draft_goes(id, "m4").unwrap();
        s.draft_went(id, a, &d("fyra"), "m4").unwrap();
        on_it(10, "m4", 100);
        s.gone(there, &[10]).unwrap();
        assert_eq!(on_it(10, "m4", 130), 1);
        assert!(s.drafts().unwrap().iter().all(|x| x.elsewhere || x.draft.body == "tre"));
    }

    #[test]
    fn a_draft_stays_when_its_conversation_goes() {
        let (s, a, [inb, ..]) = store();
        s.set_folders(a, &[("INBOX", Role::Inbox), ("A", Role::Archive), ("D", Role::Drafts)].map(|(n, r)| (n.into(), n.into(), r)))
            .unwrap();
        let there = s.folder_of(a, Role::Drafts).unwrap().unwrap();
        let mut ids = s.arrived(inb, &[arrived(1, "eva@b.se", "Hej", "1", "", "")]).unwrap();
        s.arrived(there, &[arrived(2, "jag@exempel.se", "Re: Hej", "2", "<1>", "")]).unwrap();
        ids.extend(s.list(&Filter::new(View::Role(Role::Drafts))).unwrap()[0].messages.clone());
        s.move_to(&ids, Role::Archive, 0).unwrap();
        assert_eq!(s.message(ids[0]).unwrap().unwrap().role, Role::Archive);
        assert_eq!(s.message(*ids.last().unwrap()).unwrap().unwrap().role, Role::Drafts);
        // All else there is are those that the user has sent
        s.set_folders(
            a,
            &[("INBOX", Role::Inbox), ("A", Role::Archive), ("D", Role::Drafts), ("S", Role::Sent)].map(|(n, r)| (n.into(), n.into(), r)),
        )
        .unwrap();
        let sent = s.folder_of(a, Role::Sent).unwrap().unwrap();
        s.arrived(sent, &[arrived(3, "jag@exempel.se", "Re: Hej", "3", "<1>", "")]).unwrap();
        let own = s.list(&Filter::new(View::Role(Role::Sent))).unwrap()[0].messages.clone();
        s.move_to(&[own[0], *ids.last().unwrap()], Role::Archive, 0).unwrap();
        assert_eq!(s.message(own[0]).unwrap().unwrap().role, Role::Archive);
        s.move_to(&ids[1..], Role::Archive, 0).unwrap();
        assert_eq!(s.message(*ids.last().unwrap()).unwrap().unwrap().role, Role::Archive);
    }

    #[test]
    fn those_who_are_written_to_together() {
        let (s, ..) = store();
        let a = |n: &str, e: &str| Address { name: n.into(), email: e.into() };
        s.save_group(" Familjen ", &[a("Ek, Bo", "bo@b.se"), a("", "eva@b.se")]).unwrap();
        s.save_group("familjen", &[a("Ek, Bo", "bo@b.se"), a("", "nora@b.se")]).unwrap();
        let g = s.groups().unwrap();
        assert_eq!((g.len(), g[0].name.as_str()), (1, "Familjen"));
        assert_eq!(crate::address::parse_list(&g[0].body), [a("Ek, Bo", "bo@b.se"), a("", "nora@b.se")]);
        s.drop_group(g[0].id).unwrap();
        assert!(s.groups().unwrap().is_empty());
    }

    #[test]
    fn a_draft_on_the_server() {
        let (s, a, _) = store();
        s.set_folders(a, &[("INBOX", Role::Inbox), ("Trash", Role::Trash), ("D", Role::Drafts)].map(|(n, r)| (n.into(), n.into(), r)))
            .unwrap();
        let there = s.folder_of(a, Role::Drafts).unwrap().unwrap();
        let mut d = Draft { body: "ett".into(), ..Draft::default() };
        let id = s.save_draft(None, a, &d).unwrap();
        let now = when::now();
        assert!(s.draft_due(a, now).unwrap().is_none() && s.next_draft(a).unwrap().unwrap() > now + 100);
        assert!(s.put_down(id).unwrap() && s.draft_due(a, now + 1).unwrap().unwrap().1 == d);
        // Changed while it was on its way: it goes again, in place of the first
        s.draft_goes(id, "m1").unwrap();
        let first = d.clone();
        d.body = "två".into();
        s.save_draft(Some(id), a, &d).unwrap();
        s.draft_went(id, a, &first, "m1").unwrap();
        assert!(s.waiting(a, now + 9).unwrap().is_empty() && s.put_down(id).unwrap());
        s.arrived(there, &[arrived(7, "jag@exempel.se", "", "m1", "", "")]).unwrap();
        assert_eq!((s.drafts_seen(there).unwrap(), s.drafts().unwrap().len()), (0, 1));
        // It was never heard whether the second came through
        s.draft_goes(id, "m2").unwrap();
        s.draft_goes(id, "m3").unwrap();
        let (_, now_d) = s.draft_due(a, now + AGAIN + 9).unwrap().unwrap();
        s.draft_went(id, a, &now_d, "m3").unwrap();
        let ops = || {
            let v = s.waiting(a, when::now() + 1).unwrap();
            v.iter().for_each(|w| s.done(w.id).unwrap());
            v.into_iter()
                .map(|w| if let Op::Delete { message_id, uid, own: true, .. } = w.op { (message_id, uid) } else { panic!("{w:?}") })
                .collect::<Vec<_>>()
        };
        assert_eq!(ops(), [("m2".to_string(), None), ("m1".to_string(), Some(7))]);
        // One that has not been seen there is not gone
        assert_eq!((s.drafts_seen(there).unwrap(), s.drafts().unwrap().len(), s.next_draft(a).unwrap()), (0, 1, None));
        let ids = s.arrived(there, &[arrived(8, "jag@exempel.se", "", "m3", "", "")]).unwrap();
        s.drafts_seen(there).unwrap();
        assert_eq!(s.drafts().unwrap().len(), 1);
        // Thrown away, and taken back
        let was = s.drop_draft(id).unwrap().unwrap();
        let moves = s.trash_draft(a, &was).unwrap();
        assert!(moves.len() == 1 && s.drafts().unwrap().is_empty() && s.message(ids[0]).unwrap().unwrap().role == Role::Trash);
        s.undo(&moves).unwrap();
        s.save_draft(None, a, &was).unwrap();
        s.drafts_seen(there).unwrap();
        assert_eq!(s.drafts().unwrap().len(), 1);
        // Gone there, but changed here: it stays. And not, when nothing was.
        s.gone(there, &[8]).unwrap();
        assert_eq!(s.drafts_seen(there).unwrap(), 0);
        s.c().execute("UPDATE drafts SET due = NULL", []).unwrap();
        assert_eq!((s.drafts_seen(there).unwrap(), s.drafts().unwrap().len()), (1, 0));
        // Sent while it was on its way there
        let b = Built { raw: b"x".to_vec(), message_id: "i".into(), recipients: vec!["bo@b.se".into()] };
        let id = s.save_draft(None, a, &d).unwrap();
        s.draft_goes(id, "m4").unwrap();
        s.send_saved(Some(id), a, &d, &b, now).unwrap();
        s.draft_went(id, a, &d, "m4").unwrap();
        assert_eq!(ops(), [("m4".to_string(), None), ("m4".to_string(), None)]);
        // Written from another account now
        let other = s.add_account(Provider::Google, "du@exempel.se", "Du").unwrap();
        let id = s.save_draft(None, a, &Draft { mine: "m5".into(), ..d.clone() }).unwrap();
        s.save_draft(Some(id), other, &d).unwrap();
        assert_eq!((ops(), s.drafts().unwrap()[0].draft.mine.as_str()), (vec![("m5".to_string(), None)], ""));
    }

    #[test]
    fn on_its_way_out() {
        let (s, a, _) = store();
        let d = Draft { to: "bo@b.se".into(), subject: "x".into(), ..Draft::default() };
        let b = Built { raw: b"x".to_vec(), message_id: "i".into(), recipients: vec!["bo@b.se".into()] };
        let now = when::now();
        let id = s.send(a, &d, &b, now + 10).unwrap();
        assert!(s.take_outgoing(a, now).unwrap().is_none());
        assert_eq!(s.unsend(id).unwrap().unwrap().draft, d);
        let id = s.send(a, &d, &b, now).unwrap();
        let o = s.take_outgoing(a, now).unwrap().unwrap();
        // On its way: neither taken back nor sent twice
        assert!(s.take_outgoing(a, now).unwrap().is_none() && s.unsend(id).unwrap().is_none());
        s.not_sent(id, Some("nej")).unwrap();
        assert!(s.take_outgoing(a, now + 99).unwrap().is_none() && s.outbox().unwrap()[0].error.is_some());
        s.send_again(id, now).unwrap();
        s.take_outgoing(a, now).unwrap().unwrap();
        s.sent(&o, Given::Same).unwrap();
        assert!(s.outbox().unwrap().is_empty());
        let n = s.save_draft(None, a, &d).unwrap();
        assert_eq!(s.save_draft(Some(n), a, &d).unwrap(), n);
        assert_eq!(s.drafts().unwrap().len(), 1);
        s.drop_draft(n).unwrap();
        assert!(s.drafts().unwrap().is_empty());
    }

    #[test]
    fn an_account_leaves_nothing_behind() {
        let (s, a, [inb, ..]) = store();
        let ids = s.arrived(inb, &[arrived(1, "a@b.se", "Ett", "1", "", "")]).unwrap();
        s.set_body(ids[0], b"\r\nhej").unwrap();
        s.validity(inb, 5).unwrap();
        assert_eq!(inbox(&s).len(), 1);
        s.validity(inb, 6).unwrap();
        assert!(inbox(&s).is_empty());
        s.arrived(inb, &[arrived(1, "a@b.se", "Ett", "1", "", "")]).unwrap();
        s.remove_account(a).unwrap();
        for t in ["messages", "folders", "bodies", "refs", "ops"] {
            assert_eq!(s.c().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap(), 0, "{t}");
        }
    }

    /// A database from the first version, with things in it.
    #[test]
    fn from_what_came_between_two_versions() {
        let d = tempfile::tempdir().unwrap();
        let (p, key) = (d.path().join("mail.db"), "ab".repeat(32));
        {
            let c = Connection::open(&p).unwrap();
            c.pragma_update(None, "key", format!("x'{key}'")).unwrap();
            let some =
                THIRD.lines().filter(|l| !l.contains("looked") && !l.contains("groups") && !l.contains("only_last")).collect::<String>();
            c.execute_batch(&format!("BEGIN; {TABLES} {SECOND} {some} COMMIT;")).unwrap();
        }
        for _ in 0..2 {
            let (s, aside) = Store::open(&p, &key).unwrap();
            assert_eq!(aside, Opened::Whole);
            let a = s.add_account(Provider::Google, "jag@exempel.se", "Jag").unwrap();
            s.save_draft(None, a, &Draft::default()).unwrap();
            s.save_group("x", &[]).unwrap();
            s.keep_only_last("eva@b.se", true).unwrap();
        }
    }

    #[test]
    fn from_the_first_version() {
        let d = tempfile::tempdir().unwrap();
        let (p, key) = (d.path().join("mail.db"), "ab".repeat(32));
        {
            let c = Connection::open(&p).unwrap();
            c.pragma_update(None, "key", format!("x'{key}'")).unwrap();
            c.execute_batch(&format!("BEGIN; {TABLES} COMMIT;")).unwrap();
            c.execute_batch(
                "INSERT INTO accounts(id, provider, email, name, color) VALUES(1, 'google', 'jag@exempel.se', 'Jag', 0);
                 INSERT INTO folders(id, account, name, title, role, validity) VALUES(1, 1, 'INBOX', 'INBOX', 0, 7), (2, 1, 'Trash', 'Trash', 4, 7);
                 INSERT INTO messages(id, account, folder, uid, hash, thread, date, sort, seen, starred, answered, from_email, category, head, files, size) VALUES(41, 1, 1, 9, 'h', 41, 5, 5, 0, 0, 0, 'eva@bosse.se', 0, '{}', 0, 9);
                 INSERT INTO bodies VALUES('h', x'41');
                 INSERT INTO ops(id, account, op, not_before) VALUES(50, 1, '{\"Move\":{\"message\":41,\"from\":1,\"uid\":9,\"to\":2,\"message_id\":\"a\"}}', 0);",
            )
            .unwrap();
        }
        let (s, aside) = Store::open(&p, &key).unwrap();
        assert!(aside == Opened::Whole && !s.name_files().unwrap(), "the letter has no files");
        // The one that only looks has to write down what it has found
        let f = Filter { query: Query::parse("brev -elefant"), ..Filter::new(View::Everywhere) };
        assert!(s.list(&f).unwrap().is_empty());
        assert!(inbox(&s).len() == 1 && s.wordless(1, 99, 9).unwrap().is_empty());
        assert!(matches!(s.waiting(1, 5).unwrap()[0].op, Op::Move { validity: 0, .. }));
        // New ones begin after all that there was
        assert!(s.save_draft(None, 1, &Draft::default()).unwrap() > 50);
        drop(s);
        assert_eq!(inbox(&Store::open(&p, &key).unwrap().0).len(), 1);
    }

    #[test]
    fn numbers_are_not_used_again() {
        let (s, a, _) = store();
        let one = s.save_draft(None, a, &Draft::default()).unwrap();
        s.drop_draft(one).unwrap();
        let two = s.save_draft(None, a, &Draft::default()).unwrap();
        assert!(two > one && s.save_draft(Some(two), a, &Draft::default()).unwrap() == two);
    }

    #[test]
    fn too_late_to_take_back() {
        let (s, a, [inb, ..]) = store();
        s.arrived(inb, &[arrived(1, "Anna <anna@bosse.se>", "Ett", "1", "", "")]).unwrap();
        let undo = s.move_to(&inbox(&s)[0].messages, Role::Trash, 0).unwrap();
        // It is being done just now: moved back afterwards, not forgotten
        let first = s.waiting(a, when::now()).unwrap();
        assert!(s.begin(&first).unwrap() == first && s.begin(&first).unwrap().is_empty());
        s.undo(&undo).unwrap();
        s.done(undo[0].0).unwrap();
        assert_eq!((inbox(&s).len(), s.waiting(a, when::now()).unwrap().len()), (1, 1));
        s.begin(&s.waiting(a, when::now()).unwrap()[..1]).unwrap();
        s.begin_again(a).unwrap();
        assert_eq!(s.waiting(a, when::now()).unwrap().len(), 1);
    }

    #[test]
    fn what_was_written_before() {
        let (s, a, [_, sent, ..]) = store();
        let get = |uid: u32, to: &str| {
            let mut x = arrived(uid, "jag@exempel.se", &format!("nr {uid}"), &uid.to_string(), "", "");
            x.header = String::from_utf8(x.header).unwrap().replacen("Subject:", &format!("To: {to}\r\nSubject:"), 1).into_bytes();
            x
        };
        let ids = s.arrived(sent, &[get(1, "bo@b.se"), get(2, "anna@b.se"), get(3, "bo@b.se"), get(4, "bo@b.se")]).unwrap();
        let ids = if ids.is_empty() {
            s.list(&Filter::new(View::Role(Role::Sent))).unwrap().iter().flat_map(|r| r.messages.clone()).collect()
        } else {
            ids
        };
        for id in ids {
            let n = s.message(id).unwrap().unwrap().uid.unwrap();
            let words = if n == 4 {
                "Ok".into()
            } else {
                format!(
                    "Hej, det här är brev nummer {n}.\r\n\r\n> HEMLIGT från Bo?\r\n\r\nJa.\r\n\r\nDen 1 maj 2026 skrev Bo:\r\n> gammalt"
                )
            };
            s.set_body(id, format!("Subject: nr {n}\r\n\r\n{words}\r\n").as_bytes()).unwrap();
        }
        let v = s.written(a, "ANNA@b.se", 5).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!(v[0], "Hej, det här är brev nummer 2.\n\n\nJa.");
        assert_eq!(s.written(a, "", 1).unwrap().len(), 1);
    }

    #[test]
    fn what_is_not_in_the_inbox() {
        let (s, _, [inb, _, all, _]) = store();
        let v = [arrived(1, "Bo <bo@b.se>", "Ett", "1", "", ""), arrived(2, "Bo <bo@b.se>", "Två", "2", "", "")];
        s.arrived(inb, &v[..1]).unwrap();
        s.arrived(all, &v).unwrap();
        let mut f = Filter::new(View::Everywhere);
        f.query = Query::parse("-i:inkorgen");
        assert_eq!(s.list(&f).unwrap().iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(), ["Två"]);
    }

    #[test]
    fn what_an_answer_is_about() {
        let (s, a, [inb, sent, ..]) = store();
        let v = [
            arrived(1, "Bo <bo@b.se>", "Ett", "1", "", ""),
            arrived(2, "Bo <bo@b.se>", "Re: Ett", "2", "<1>", ""),
            arrived(3, "Bo <bo@b.se>", "Två", "3", "", ""),
        ];
        let ids = s.arrived(inb, &v).unwrap();
        s.arrived(sent, &[arrived(1, "Jag <jag@exempel.se>", "Re: Ett", "4", "<2>", "")]).unwrap();
        let answers = s.message(ids[1]).unwrap().unwrap().head.message_id;
        assert_eq!(s.answered_in(a, &answers).unwrap(), ids[..2]);
        assert!(s.answered_in(a, "").unwrap().is_empty() && s.answered_in(a + 1, &answers).unwrap().is_empty());
    }

    #[test]
    fn sorted_by_who_wrote() {
        let (s, a, [inb, _, all, _]) = store();
        let get = |uid, from: &str, more: &str| {
            let mut x = arrived(uid, from, &format!("nr {uid}"), &uid.to_string(), "", more);
            x.received = when::now() + 5;
            x
        };
        s.set_rule(a, "Bo@bosse.se", Some(all)).unwrap();
        // What is new from there, and nothing else, and without a word
        let mut old = get(1, "Bo <bo@bosse.se>", "");
        old.received = 0;
        old.header = String::from_utf8(old.header).unwrap().replace(" 2026 ", " 2020 ").into_bytes();
        let told = s.arrived(inb, &[old, get(2, "Bo <bo@bosse.se>", ""), get(3, "Anna <anna@bosse.se>", "")]).unwrap();
        assert_eq!(told.len(), 2);
        assert_eq!(s.list(&Filter::new(View::Folder(all))).unwrap()[0].subject, "nr 2");
        assert_eq!(s.rules().unwrap(), [(a, "Bo@bosse.se".to_string(), all)]);
        // Put back in another program, it stays
        let mut again = get(2, "Bo <bo@bosse.se>", "");
        s.c().execute("DELETE FROM ops", []).unwrap();
        s.arrived(all, std::slice::from_ref(&again)).unwrap();
        again.uid = 20;
        s.arrived(inb, &[again]).unwrap();
        assert!(inbox(&s).iter().any(|r| r.subject == "nr 2"));
        s.set_rule(a, "bo@bosse.se", None).unwrap();
        assert_eq!(s.arrived(inb, &[get(4, "Bo <bo@bosse.se>", "")]).unwrap().len(), 1);
    }

    #[test]
    fn blocked_and_muted() {
        let (s, a, [inb, _, all, trash]) = store();
        s.arrived(inb, &[arrived(1, "Anna <anna@bosse.se>", "Ett", "1", "", ""), arrived(2, "Bo <bo@bosse.se>", "Två", "2", "", "")])
            .unwrap();
        let of = |n: &str| inbox(&s).into_iter().find(|r| r.subject == n).unwrap();
        s.mute(&of("Ett").messages, true).unwrap();
        assert!(of("Ett").muted && !of("Två").muted);
        assert!(s.arrived(inb, &[arrived(3, "Bo <bo@bosse.se>", "Re: Ett", "3", "<1>", "")]).unwrap().is_empty());
        assert_eq!(s.uids(all).unwrap().len(), 0);
        assert_eq!(s.list(&Filter::new(View::Folder(all))).unwrap().len(), 1);
        s.mute(&of("Ett").messages, false).unwrap();
        assert_eq!(s.arrived(inb, &[arrived(4, "Bo <bo@bosse.se>", "Re: Ett", "4", "<1>", "")]).unwrap().len(), 1);
        // There is no folder for spam here: it stays, but nothing is said
        s.block("Bo@bosse.se", true).unwrap();
        assert_eq!(s.blocked().unwrap()[0].email, "bo@bosse.se");
        assert!(s.arrived(inb, &[arrived(5, "Bo <bo@bosse.se>", "Fem", "5", "", "")]).unwrap().is_empty());
        let f = [("INBOX", Role::Inbox), ("Trash", Role::Trash), ("Spam", Role::Junk)];
        s.set_folders(a, &f.map(|(n, r)| (n.to_string(), n.to_string(), r))).unwrap();
        assert!(s.arrived(inb, &[arrived(6, "Bo <bo@bosse.se>", "Sex", "6", "", "")]).unwrap().is_empty());
        assert!(inbox(&s).iter().all(|r| r.subject != "Sex") && trash > 0);
        s.block("bo@bosse.se", false).unwrap();
        assert_eq!(s.arrived(inb, &[arrived(7, "Bo <bo@bosse.se>", "Sju", "7", "", "")]).unwrap().len(), 1);
    }

    #[test]
    fn nobody_answered() {
        let (s, a, [inb, sent, ..]) = store();
        let me = Address::new("Jag", "jag@exempel.se");
        let send = |days| {
            let d =
                Draft { to: "anna@bosse.se".into(), subject: "Fråga".into(), body: "?".into(), remind: Some(days), ..Draft::default() };
            let id = s.send(a, &d, &d.build(&me).unwrap(), 0).unwrap();
            let o = s.outbox().unwrap().into_iter().find(|o| o.id == id).unwrap();
            s.sent(&o, Given::Same).unwrap();
            o.built.message_id
        };
        let (one, two) = (send(1), send(1));
        s.arrived(sent, &[arrived(1, "jag@exempel.se", "Ett", &one, "", ""), arrived(2, "jag@exempel.se", "Två", &two, "", "")]).unwrap();
        assert_eq!((inbox(&s).len(), s.counts().unwrap().snoozed), (0, 2));
        // A machine's answer is none
        s.arrived(inb, &[arrived(3, "Anna <anna@bosse.se>", "Borta", "x", &format!("<{one}>"), "Auto-Submitted: auto-replied\r\n")])
            .unwrap();
        s.arrived(inb, &[arrived(4, "Anna <anna@bosse.se>", "Re: Två", "y", &format!("<{two}>"), "")]).unwrap();
        assert_eq!((inbox(&s).len(), s.counts().unwrap().snoozed), (2, 1));
        assert_eq!(s.wake(when::now() + 2 * 86_400).unwrap().len(), 1);
        let v = inbox(&s);
        assert!(v.len() == 2 && v[0].unanswered && !v[1].unanswered, "{v:?}");
        // Put away, it is still among the sent
        s.move_to(&v[0].messages, Role::Archive, 0).unwrap();
        assert_eq!((inbox(&s).len(), s.uids(sent).unwrap().len()), (1, 2));
        assert_eq!(s.list(&Filter::new(View::Role(Role::Sent))).unwrap().len(), 2);
    }

    #[test]
    fn moved_but_not_there() {
        let (s, _, [inb, _, all, _]) = store();
        let two = [arrived(1, "Anna <anna@bosse.se>", "Ett", "1", "", ""), arrived(2, "Bo <bo@bosse.se>", "Två", "2", "", "")];
        s.arrived(inb, &two).unwrap();
        // Gmail has the first one there already
        s.arrived(all, &two[..1]).unwrap();
        for r in inbox(&s) {
            for (op, _) in s.move_to(&r.messages, Role::Archive, 0).unwrap() {
                assert!(s.unsettled(all).unwrap().iter().all(|(id, _)| !r.messages.contains(id)));
                s.done(op).unwrap();
            }
        }
        let left = s.unsettled(all).unwrap();
        assert_eq!((left.len(), left[0].1.as_str()), (1, "2"));
        s.settle(left[0].0, Some(8)).unwrap();
        assert!(s.unsettled(all).unwrap().is_empty());
        assert_eq!(s.uids(all).unwrap().iter().map(|u| u.0).collect::<Vec<_>>(), [1, 8]);
    }
}
