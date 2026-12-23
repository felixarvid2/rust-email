//! The AI agent of the LFS build (goose, https://github.com/felixarvid2/LFS):
//! where it is, who answers, and what must never be sent to it. The same code
//! as in Hylla, the file manager there, but for what only files need.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{env, fs};

use regex::{Captures, Regex};

use crate::tr;

const CONFIG: &str = "/etc/ai/agent.toml";
const SECRET: &str = "/etc/ai/client/goose-secret";
/// There while `ai-local on` has the model of this computer answer.
const LOCAL: &str = "/run/ai-local/active";

fn config_file() -> PathBuf {
    env::var_os("AI_AGENT_CONFIG").map_or_else(|| CONFIG.into(), PathBuf::from)
}

/// Whether this computer has the agent. Without it nothing of it is shown.
pub fn installed() -> bool {
    config_file().is_file()
}

#[derive(Debug, Clone, Default)]
pub struct Setup {
    /// ws://host:port/acp
    pub url: String,
    /// Who gets what is asked, or None when it stays on this computer.
    pub provider: Option<String>,
    redact_keys: Vec<String>,
    redact_patterns: Vec<String>,
}

impl Setup {
    pub fn load() -> Result<Self, String> {
        Self::read(&config_file(), Path::new(LOCAL).exists())
    }

    pub(crate) fn read(file: &Path, local: bool) -> Result<Self, String> {
        let text = fs::read_to_string(file).map_err(|e| format!("{}: {}", file.display(), e))?;
        Self::parse(&text, local).map_err(|e| format!("{}: {e}", file.display()))
    }

    fn parse(text: &str, local: bool) -> Result<Self, String> {
        let t: toml::Table = text.parse().map_err(|e: toml::de::Error| e.message().to_string())?;
        let get = |section: &str, key: &str| t.get(section).and_then(|s| s.get(key));
        let word = |section, key| get(section, key).and_then(toml::Value::as_str).unwrap_or_default().to_string();
        let words = |key: &str| match get("privacy", key) {
            None => Ok(vec![]),
            // What is not understood may be something that was to be kept secret
            Some(v) => v
                .as_array()
                .and_then(|a| a.iter().map(|s| s.as_str().map(String::from)).collect::<Option<Vec<_>>>())
                .ok_or(format!("[privacy] {key}")),
        };
        let host = Some(word("goose", "host")).filter(|h| !h.is_empty()).unwrap_or_else(|| "127.0.0.1".into());
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        let port = get("goose", "port").map_or(Some(3284), toml::Value::as_integer).filter(|p| (1..=65535).contains(p));
        let port = port.ok_or("[goose] port")?;
        let base = word("provider", "base_url");
        let url = url::Url::parse(&base).ok();
        let server = url.as_ref().and_then(url::Url::host_str).unwrap_or_default();
        let here = ["127.0.0.1", "localhost", "[::1]"].contains(&server);
        let server = url.as_ref().and_then(url::Url::port).map_or(server.to_string(), |p| format!("{server}:{p}"));
        let provider = match word("provider", "type").as_str() {
            // The agent itself is on another computer
            _ if !["127.0.0.1", "localhost", "[::1]"].contains(&host.as_str()) => Some(host.clone()),
            _ if local => None,
            "local" if base.is_empty() || here => None,
            _ if here => None,
            "anthropic" if base.is_empty() => Some("Anthropic".to_string()),
            _ if !server.is_empty() => Some(server),
            "openai" => Some("OpenAI".into()),
            "openrouter" => Some("OpenRouter".into()),
            "google" | "gemini" => Some("Google".into()),
            other => Some(other.to_string()),
        };
        Ok(Self {
            url: format!("ws://{host}:{port}/acp"),
            provider,
            redact_keys: words("redact_keys")?,
            redact_patterns: words("redact_patterns")?,
        })
    }

    pub fn redactor(&self) -> Result<Redactor, String> {
        Redactor::new(&self.redact_keys, &self.redact_patterns)
    }
}

/// The secret that goose asks for: $AI_ACP_SECRET or the file that the group
/// ai-users can read.
pub fn secret() -> Result<String, String> {
    if let Ok(s) = env::var("AI_ACP_SECRET")
        && !s.trim().is_empty()
    {
        return Ok(s.trim().into());
    }
    fs::read_to_string(SECRET).map(|s| s.trim().to_string()).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => tr(
            "Du är inte med i gruppen ai-users. Kör sudo usermod -aG ai-users $USER, och logga ut och in.",
            "You are not in the group ai-users. Run sudo usermod -aG ai-users $USER, then log out and in.",
        )
        .into(),
        ErrorKind::NotFound => tr(
            "Agentens nyckel saknas. Kör system/install-agent.sh som root.",
            "The agent's key is missing. Run system/install-agent.sh as root.",
        )
        .into(),
        _ => format!("{SECRET}: {e}"),
    })
}

const REDACTED: &str = "[REDACTED]";

/// Takes secrets out of text before it is sent. The same rules as the agent's
/// own tools have (agent/src/ai_agent/redact.py in the LFS build).
pub struct Redactor {
    pem: Regex,
    header: Regex,
    url: Regex,
    token: Regex,
    pair: Regex,
    extra: Vec<Regex>,
}

const KEYS: [&str; 18] = [
    "password",
    "passwd",
    "pwd",
    "psk",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "auth_key",
    "client_secret",
    "access_key",
    "private_key",
    "lösenord",
    "lösen",
    "pinkod",
    "wep-key[0-3]",
];

impl Redactor {
    /// A rule that is not understood is an error: then nothing may be sent.
    fn new(keys: &[String], patterns: &[String]) -> Result<Self, String> {
        let mut all: Vec<String> = KEYS.iter().map(|k| (*k).into()).chain(keys.iter().map(|k| regex::escape(k))).collect();
        all.sort_by_key(|k| std::cmp::Reverse(k.len()));
        let make = |s: &str| Regex::new(s).map_err(|_| format!("[privacy] {s}"));
        Ok(Self {
            // To the end when there is no end: the text may have been cut
            pem: make(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)")?,
            header: make(r"(?i)\b(authorization\s*:\s*(?:bearer|basic|token)\s+)\S+")?,
            url: make(r"(?i)([a-z][a-z0-9+.-]*://[^/\s:@]+:)[^@\s/]+@")?,
            token: make(
                r"\b(?:sk-ant-[A-Za-z0-9_\-]{10,}|sk-[A-Za-z0-9_\-]{20,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[abprs]-[A-Za-z0-9\-]{10,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})",
            )?,
            pair: make(&format!(
                r#"(?i)(["']?\b(?:[a-z0-9]+[_-])*(?:{})\b["']?\s*[=:]\s*)("[^"\n]*"|'[^'\n]*'|[^\s,;}}\]]+)"#,
                all.join("|")
            ))?,
            extra: patterns.iter().map(|p| make(p)).collect::<Result<_, _>>()?,
        })
    }

    pub fn clean(&self, text: &str) -> String {
        let t = self.pem.replace_all(text, "[REDACTED PRIVATE KEY]");
        let t = self.header.replace_all(&t, format!("${{1}}{REDACTED}"));
        let t = self.url.replace_all(&t, format!("${{1}}{REDACTED}@"));
        let t = self.token.replace_all(&t, REDACTED);
        let t = self.pair.replace_all(&t, |c: &Captures| {
            let quote = c[2].chars().next().filter(|q| matches!(q, '"' | '\'')).map(String::from).unwrap_or_default();
            if c[2].starts_with("[REDACTED") { c[0].to_string() } else { format!("{}{quote}{REDACTED}{quote}", &c[1]) }
        });
        self.extra.iter().fold(t.into_owned(), |t, r| r.replace_all(&t, REDACTED).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_answers() {
        let who = |s: &str, local| Setup::parse(s, local).unwrap().provider;
        assert_eq!(who("[provider]\ntype = \"anthropic\"", false).as_deref(), Some("Anthropic"));
        assert_eq!(who("[provider]\ntype = \"anthropic\"", true), None);
        assert_eq!(who("[provider]\ntype = \"local\"", false), None);
        let other = "[provider]\ntype = \"openai-compatible\"\nbase_url = ";
        assert_eq!(who(&format!("{other}\"https://api.example.com/v1\""), false).as_deref(), Some("api.example.com"));
        assert_eq!(who(&format!("{other}\"http://localhost:8080\""), false), None);
        assert_eq!(who(&format!("{other}\"http://localhost.example.com\""), false).as_deref(), Some("localhost.example.com"));
        // A "local" one that is somewhere else is not on this computer
        assert_eq!(who("[provider]\ntype = \"local\"\nbase_url = \"http://10.0.0.2:80\"", false).as_deref(), Some("10.0.0.2"));
        assert_eq!(who(&format!("{other}\"http://localhost:80@example.com\""), false).as_deref(), Some("example.com"));
        assert_eq!(who("[provider]\ntype = \"local\"\n[goose]\nhost = \"10.0.0.2\"", false).as_deref(), Some("10.0.0.2"));
        assert_eq!(Setup::parse("", false).unwrap().url, "ws://127.0.0.1:3284/acp");
        assert_eq!(Setup::parse("[goose]\nhost = \"::1\"\nport = 9", false).unwrap().url, "ws://[::1]:9/acp");
        for bad in ["[goose]\nport = 0", "[goose]\nport = \"x\"", "[privacy]\nredact_keys = \"/x\"", "[", "[privacy]\nredact_keys = [1]"] {
            assert!(Setup::parse(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn secrets_are_taken_out() {
        let s = Setup::parse("[privacy]\nredact_keys = [\"kod\"]\nredact_patterns = ['\\b(19|20)?\\d{6}[-+]\\d{4}\\b']", false).unwrap();
        let r = s.redactor().unwrap();
        for (text, clean) in [
            ("password=hemligt mer", "password=[REDACTED] mer"),
            (r#"{"api_key": "a b", "x": 1}"#, r#"{"api_key": "[REDACTED]", "x": 1}"#),
            ("DB_PASSWORD='x y'", "DB_PASSWORD='[REDACTED]'"),
            ("Lösenord: abc", "Lösenord: [REDACTED]"),
            ("kod: 1234", "kod: [REDACTED]"),
            ("Failed password for user", "Failed password for user"),
            ("född 19900101-1234.", "född [REDACTED]."),
            ("https://a:b@x.se/", "https://a:[REDACTED]@x.se/"),
            ("Authorization: Bearer abc", "Authorization: Bearer [REDACTED]"),
            ("nyckel ghp_aaaaaaaaaaaaaaaaaaaaaaaa", "nyckel [REDACTED]"),
            ("a\n-----BEGIN RSA PRIVATE KEY-----\nxx\n-----END RSA PRIVATE KEY-----\nb", "a\n[REDACTED PRIVATE KEY]\nb"),
            ("-----BEGIN PRIVATE KEY-----\nxx cut", "[REDACTED PRIVATE KEY]"),
        ] {
            assert_eq!(r.clean(text), clean);
        }
        // Python knows it, this does not: better to send nothing
        assert!(Setup::parse("[privacy]\nredact_patterns = ['(?=x)']", false).unwrap().redactor().is_err());
    }
}
