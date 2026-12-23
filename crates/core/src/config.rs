//! What the user has chosen: ~/.config/kuvert/config.toml. No secrets are
//! kept here; those are in the keyring (secrets.rs).

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

fn base(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

pub(crate) fn config_home() -> PathBuf {
    base("XDG_CONFIG_HOME", ".config")
}

pub(crate) fn data_home() -> PathBuf {
    base("XDG_DATA_HOME", ".local/share")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

pub fn config_dir() -> PathBuf {
    config_home().join("kuvert")
}

pub fn data_dir() -> PathBuf {
    data_home().join("kuvert")
}

/// A folder that only the user can look into.
pub fn private_dir(p: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
}

/// Written beside and then put in place, so that a full disk never leaves
/// half a file; and only for the user.
pub fn write_private(p: &Path, data: &[u8]) -> std::io::Result<()> {
    let folder = p.parent().unwrap_or(Path::new("/"));
    private_dir(folder)?;
    let tmp = p.with_extension(format!("new{}", std::process::id()));
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, p)
}

/// What the program is called with Google or Microsoft: made once by the one
/// who builds or uses it, see docs/inloggning.md.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Client {
    pub client_id: String,
    /// Google gives desktop programs one too, but does not see it as secret.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clients {
    pub google: Client,
    pub microsoft: Client,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Seconds in which a sent message can be taken back.
    pub undo_seconds: u32,
    /// Important, notices and newsletters apart in the inbox.
    pub split: bool,
    /// Two rows for each conversation in the list, and not three.
    pub dense: bool,
    /// The next conversation is opened when one is archived or thrown away.
    pub open_next: bool,
    /// Single letters do things, as in Gmail.
    pub letter_keys: bool,
    pub notify: bool,
    /// Only of mail from those that the user cares most about.
    pub notify_dear: bool,
    /// Goes on getting mail when its window is closed.
    pub background: bool,
    /// The user has been told of that.
    pub background_told: bool,
    /// How large the text in the messages is, in percent.
    pub text_size: u32,
    /// Words that are spelled wrong are marked.
    pub spelling: bool,
    /// Those that are right although no dictionary has them.
    pub words: Vec<String>,
    /// Senders whose pictures are fetched from the network without asking.
    pub pictures_from: Vec<String>,
    /// Accounts that Microsoft does not let send with SMTP.
    pub no_smtp: Vec<String>,
    /// The one that the user has let read mail that is asked about:
    /// "" for this computer, otherwise the provider's name.
    pub agent_reader: Option<String>,
    /// Only ask the agent when the model runs on this computer.
    pub agent_only_here: bool,
    /// What it writes is to sound like the user: it reads some of what the
    /// user has sent.
    pub agent_style: bool,
    /// It reads the files too, and not only the messages.
    pub agent_files: bool,
    pub oauth: Clients,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            undo_seconds: 10,
            split: true,
            letter_keys: true,
            open_next: true,
            notify: true,
            notify_dear: false,
            background: true,
            background_told: false,
            text_size: 100,
            dense: false,
            spelling: true,
            words: vec![],
            pictures_from: vec![],
            no_smtp: vec![],
            agent_reader: None,
            agent_only_here: false,
            agent_style: false,
            agent_files: false,
            oauth: Clients::default(),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        Self::read(&config_dir().join("config.toml"))
    }

    fn read(p: &Path) -> Self {
        let Ok(text) = fs::read_to_string(p) else { return Self::default() };
        toml::from_str(&text).unwrap_or_else(|e| {
            // Kept beside: the next change would otherwise write over it
            eprintln!("kuvert: {}: {e}", p.display());
            let _ = fs::copy(p, p.with_extension("toml.bad"));
            Self::default()
        })
    }

    pub fn save(&self) -> Result<(), String> {
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_private(&config_dir().join("config.toml"), text.as_bytes()).map_err(|e| e.to_string())
    }

    /// To multiply sizes with, whatever has been written in the file.
    pub fn scale(&self) -> f32 {
        self.text_size.clamp(80, 200) as f32 / 100.0
    }

    pub fn pictures_ok(&self, sender: &str) -> bool {
        self.pictures_from.iter().any(|s| s.eq_ignore_ascii_case(sender))
    }
}

const AUTOSTART: &str =
    "[Desktop Entry]\nType=Application\nName=Kuvert\nIcon=se.kuvert.Kuvert\nExec=kuvert --background\nTerminal=false\nNoDisplay=true\n";

fn autostart_file() -> PathBuf {
    config_home().join("autostart/se.kuvert.Kuvert.desktop")
}

/// Whether Kuvert begins when the user logs in to the computer.
pub fn autostart() -> bool {
    fs::read_to_string(autostart_file()).is_ok_and(|s| !s.lines().any(|l| l.trim().eq_ignore_ascii_case("hidden=true")))
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let p = autostart_file();
    let r = if on { write_private(&p, AUTOSTART.as_bytes()) } else { fs::remove_file(&p) };
    r.or_else(|e| if !on && e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        .map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn written_for_the_user_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b.toml");
        write_private(&p, b"x").unwrap();
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_part_is_enough_and_a_broken_one_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        fs::write(&p, "undo_seconds = 20\n[oauth.google]\nclient_id = \"a\"\n").unwrap();
        let c = Config::read(&p);
        assert_eq!((c.undo_seconds, c.split, c.oauth.google.client_id.as_str()), (20, true, "a"));
        fs::write(&p, "undo_seconds = [").unwrap();
        assert_eq!(Config::read(&p), Config::default());
        assert!(d.path().join("config.toml.bad").exists());
    }
}
