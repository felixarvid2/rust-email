//! Google and Microsoft: where to log in, and where the mail is. Everything
//! goes over TLS, and nothing here can be changed to go without it.

use std::fs;

use serde::{Deserialize, Serialize};

use crate::config::{Client, Clients, Config};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Google,
    Microsoft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    Tls,
    StartTls,
    #[cfg(any(test, feature = "test-server"))]
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Endpoints {
    pub authorize: String,
    pub token: String,
    /// Where a login can be taken back, for those that have it.
    pub revoke: Option<String>,
    pub scope: &'static str,
    /// The other way to send, for accounts that have no SMTP.
    pub other: Option<Other>,
    /// What the browser is sent back to: Microsoft only lets the port vary
    /// for the name, and Google recommends the address.
    pub redirect_host: &'static str,
    pub imap: Server,
    pub smtp: Server,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Other {
    pub scope: &'static str,
    pub url: String,
}

const SYSTEM_CLIENTS: &str = "/etc/kuvert/oauth.toml";

impl Provider {
    pub const ALL: [Self; 2] = [Self::Google, Self::Microsoft];

    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Microsoft => "Microsoft",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Microsoft => "microsoft",
        }
    }

    pub fn from_word(w: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.word() == w)
    }

    pub fn endpoints(self) -> Endpoints {
        #[cfg(any(test, feature = "test-server"))]
        if let Some(e) = test_server(self) {
            return e;
        }
        let server = |host: &str, port, security| Server { host: host.into(), port, security };
        match self {
            Self::Google => Endpoints {
                authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                token: "https://oauth2.googleapis.com/token".into(),
                revoke: Some("https://oauth2.googleapis.com/revoke".into()),
                scope: "https://mail.google.com/ openid email profile",
                other: None,
                redirect_host: "127.0.0.1",
                imap: server("imap.gmail.com", 993, Security::Tls),
                smtp: server("smtp.gmail.com", 465, Security::Tls),
            },
            Self::Microsoft => Endpoints {
                authorize: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize".into(),
                token: "https://login.microsoftonline.com/common/oauth2/v2.0/token".into(),
                revoke: None,
                scope: "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access openid email profile",
                other: Some(Other {
                    scope: "https://graph.microsoft.com/Mail.Send",
                    url: "https://graph.microsoft.com/v1.0/me/sendMail".into(),
                }),
                redirect_host: "localhost",
                imap: server("outlook.office365.com", 993, Security::Tls),
                smtp: server("smtp-mail.outlook.com", 587, Security::StartTls),
            },
        }
    }

    /// The program's own name with the provider: the user's settings first,
    /// then the computer's, then what it was built with.
    pub fn client(self, config: &Config) -> Option<Client> {
        let pick = |c: &Clients| match self {
            Self::Google => c.google.clone(),
            Self::Microsoft => c.microsoft.clone(),
        };
        let system = || toml::from_str::<Clients>(&fs::read_to_string(SYSTEM_CLIENTS).ok()?).ok();
        let (id, secret) = match self {
            Self::Google => (option_env!("KUVERT_GOOGLE_CLIENT_ID"), option_env!("KUVERT_GOOGLE_CLIENT_SECRET")),
            Self::Microsoft => (option_env!("KUVERT_MICROSOFT_CLIENT_ID"), None),
        };
        let built = Client { client_id: id.unwrap_or_default().into(), client_secret: secret.unwrap_or_default().into() };
        let mine = Some(pick(&config.oauth)).filter(|c| !c.client_id.trim().is_empty());
        mine.or_else(|| system().map(|c| pick(&c)).filter(|c| !c.client_id.trim().is_empty()))
            .or(Some(built))
            .filter(|c| !c.client_id.is_empty())
    }
}

/// Whether what was pasted can be the id that the provider gives.
pub fn looks_like_id(p: Provider, id: &str) -> bool {
    match p {
        Provider::Google => id.ends_with(".apps.googleusercontent.com") && id.len() > 30 && !id.contains(char::is_whitespace),
        Provider::Microsoft => {
            let parts: Vec<usize> = id.split('-').map(str::len).collect();
            parts == [8, 4, 4, 4, 12] && id.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
        }
    }
}

/// KUVERT_TEST_SERVER="http port,imap port,smtp port" on this computer.
#[cfg(any(test, feature = "test-server"))]
fn test_server(p: Provider) -> Option<Endpoints> {
    let v = std::env::var("KUVERT_TEST_SERVER").ok()?;
    let ports: Vec<u16> = v.split(',').filter_map(|p| p.parse().ok()).collect();
    let [http, imap, smtp] = ports[..] else { return None };
    let server = |port| Server { host: "127.0.0.1".into(), port, security: Security::None };
    Some(Endpoints {
        authorize: format!("http://127.0.0.1:{http}/authorize"),
        token: format!("http://127.0.0.1:{http}/token"),
        revoke: Some(format!("http://127.0.0.1:{http}/revoke")),
        scope: "mail",
        other: (p == Provider::Microsoft).then(|| Other { scope: "send", url: format!("http://127.0.0.1:{http}/sendMail") }),
        redirect_host: if p == Provider::Google { "127.0.0.1" } else { "localhost" },
        imap: server(imap),
        smtp: server(smtp),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_encrypted() {
        for p in Provider::ALL {
            let e = p.endpoints();
            for u in [Some(&e.authorize), Some(&e.token), e.revoke.as_ref(), e.other.as_ref().map(|o| &o.url)].into_iter().flatten() {
                assert!(u.starts_with("https://"), "{u}");
            }
            assert!(e.imap.security == Security::Tls && matches!(e.smtp.security, Security::Tls | Security::StartTls));
            assert_eq!(Provider::from_word(p.word()), Some(p));
        }
    }

    #[test]
    fn ids() {
        assert!(looks_like_id(Provider::Microsoft, "9e5f94bc-e8a4-4e73-b8be-63364c29d753"));
        assert!(!looks_like_id(Provider::Microsoft, "9e5f94bc"));
        assert!(looks_like_id(Provider::Google, "123456789012-abcdefghij.apps.googleusercontent.com"));
        assert!(!looks_like_id(Provider::Google, "min app"));
        let mut c = Config::default();
        c.oauth.microsoft.client_id = "x".into();
        assert_eq!(Provider::Microsoft.client(&c).unwrap().client_id, "x");
    }
}
