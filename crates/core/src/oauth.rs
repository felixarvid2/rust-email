//! Logging in the way Google and Microsoft want it from programs: in the
//! user's own browser (RFC 8252) with PKCE (RFC 7636). Kuvert never sees the
//! password, only a token that can be taken back.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;
use zeroize::Zeroizing;

use crate::config::Client;
use crate::provider::Provider;
use crate::secrets::{Secret, random};
use crate::{sv, tr, when};

/// How long the user has in the browser.
const PATIENCE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
pub struct Tokens {
    pub access: Secret,
    /// What new access tokens are made from; not always sent again.
    pub refresh: Option<Secret>,
    pub expires: i64,
}

/// A login that is on its way: `url` is open in the browser.
pub struct Login {
    pub url: String,
    provider: Provider,
    client: Client,
    listeners: Vec<TcpListener>,
    redirect: String,
    state: String,
    nonce: String,
    verifier: Secret,
    other: bool,
}

#[derive(Clone)]
pub struct LoggedIn {
    pub provider: Provider,
    pub email: String,
    pub name: String,
    pub tokens: Tokens,
}

pub fn http() -> Result<reqwest::Client, String> {
    let secure = !cfg!(any(test, feature = "test-server"));
    reqwest::Client::builder()
        .https_only(secure)
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kuvert")
        .build()
        .map_err(|e| e.to_string())
}

impl Login {
    /// `other`: ask for the other way to send too, which an account that has
    /// SMTP is not to be bothered with.
    pub async fn start(provider: Provider, client: Client, hint: Option<&str>, other: bool) -> Result<Self, String> {
        let ends = provider.endpoints();
        let mut listeners = vec![];
        for _ in 0..10 {
            let first = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| e.to_string())?;
            let port = first.local_addr().map_err(|e| e.to_string())?.port();
            listeners = vec![first];
            if ends.redirect_host != "localhost" {
                break;
            }
            // "localhost" may be either of them, and the browser chooses. If
            // somebody else has the other one, another number is taken.
            match TcpListener::bind(("::1", port)).await {
                Ok(l) => listeners.push(l),
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    listeners.clear();
                    continue;
                }
                Err(_) => {}
            }
            break;
        }
        let port = listeners.first().ok_or("localhost")?.local_addr().map_err(|e| e.to_string())?.port();
        let redirect = format!("http://{}:{port}", ends.redirect_host);
        let also = ends.other.as_ref().filter(|_| other).map(|o| o.scope);
        let verifier = Zeroizing::new(B64.encode(random::<48>()?));
        let (state, nonce) = (B64.encode(random::<24>()?), B64.encode(random::<24>()?));
        let mut url = Url::parse(&ends.authorize).map_err(|e| e.to_string())?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("client_id", client.client_id.trim())
                .append_pair("redirect_uri", &redirect)
                .append_pair("response_type", "code")
                .append_pair("scope", &also.map_or_else(|| ends.scope.to_string(), |a| format!("{} {a}", ends.scope)))
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge", &challenge(&verifier))
                .append_pair("code_challenge_method", "S256");
            if let Some(h) = hint {
                q.append_pair("login_hint", h);
            }
            match provider {
                Provider::Google => q.append_pair("access_type", "offline").append_pair("prompt", "consent"),
                Provider::Microsoft => q.append_pair("prompt", "select_account"),
            };
        }
        Ok(Self { url: url.into(), other: also.is_some(), provider, client, listeners, redirect, state, nonce, verifier })
    }

    /// Waits until the browser comes back, and gets the first tokens.
    pub async fn finish(self) -> Result<LoggedIn, String> {
        let code = tokio::time::timeout(PATIENCE, self.wait())
            .await
            .map_err(|_| tr("Inloggningen tog för lång tid. Försök igen.", "The login took too long. Try again.").to_string())??;
        let client = self.client;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", &self.redirect),
            ("client_id", client.client_id.trim()),
            ("code_verifier", &self.verifier),
        ];
        if !client.client_secret.is_empty() {
            form.push(("client_secret", client.client_secret.trim()));
        }
        let ends = self.provider.endpoints();
        if self.other {
            // One token is for one of the servers: this is the one for the mail
            form.push(("scope", ends.scope));
        }
        let answer = ask(&ends.token, &form).await.map_err(|e| e.words())?;
        let who = answer.id_token.as_deref().and_then(|t| identity(t, client.client_id.trim(), &self.nonce));
        let who = who.ok_or_else(|| {
            tr("Svaret från inloggningen gick inte att lita på.", "The answer from the login could not be trusted.").to_string()
        })?;
        let tokens = answer.tokens();
        if tokens.refresh.is_none() {
            return Err(tr(
                "Kontot gav ingen varaktig inloggning. Ta bort Kuvert bland kontots appar och försök igen.",
                "The account gave no lasting login. Remove Kuvert among the account's apps and try again.",
            )
            .into());
        }
        Ok(LoggedIn { provider: self.provider, email: who.0, name: who.1, tokens })
    }

    /// The code that the browser comes back with.
    async fn wait(&self) -> Result<Secret, String> {
        loop {
            let accept = futures::future::select_all(self.listeners.iter().map(|l| Box::pin(l.accept())));
            let Ok((stream, from)) = accept.await.0 else { continue };
            if !from.ip().is_loopback() {
                continue;
            }
            // One that says nothing must not keep the real one waiting
            if let Ok(Some(done)) = tokio::time::timeout(Duration::from_secs(5), self.serve(stream)).await {
                return done;
            }
        }
    }

    /// One request; None when it was not the one that is waited for.
    async fn serve(&self, mut s: TcpStream) -> Option<Result<Secret, String>> {
        let mut buf = Zeroizing::new(vec![0; 16 * 1024]);
        let mut n = 0;
        while n < buf.len() && !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            let got = s.read(&mut buf[n..]).await.ok()?;
            if got == 0 {
                break;
            }
            n += got;
        }
        let head = std::str::from_utf8(&buf[..n]).ok()?;
        let outcome = head.lines().next().and_then(|l| self.read(l));
        let page = match &outcome {
            None => {
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                return None;
            }
            Some(Ok(_)) => page(
                tr("Klart", "Done"),
                tr("Du är inloggad. Stäng fliken och gå tillbaka till Kuvert.", "You are logged in. Close this tab and go back to Kuvert."),
            ),
            Some(Err(e)) => page(tr("Det gick inte", "It did not work"), e),
        };
        let _ = s.write_all(page.as_bytes()).await;
        let _ = s.shutdown().await;
        outcome
    }

    fn read(&self, line: &str) -> Option<Result<Secret, String>> {
        let mut words = line.split(' ');
        let ("GET", path) = (words.next()?, words.next()?) else { return None };
        let url = Url::parse("http://localhost").ok()?.join(path).ok()?;
        if url.path() != "/" {
            return None;
        }
        let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
        // Any page can send the browser here; only ours knows the state
        if !same(q.get("state")?, &self.state) {
            return None;
        }
        if let Some(e) = q.get("error") {
            let more = q.get("error_description").map(|d| plain(d)).unwrap_or_default();
            return Some(Err(match e.as_str() {
                "access_denied" => tr("Inloggningen avbröts.", "The login was cancelled.").into(),
                e => format!("{} {more}", plain(e)).trim().to_string(),
            }));
        }
        Some(Ok(Zeroizing::new(q.get("code")?.clone())))
    }
}

fn challenge(verifier: &str) -> String {
    B64.encode(Sha256::digest(verifier.as_bytes()))
}

/// Compared in the same time wherever they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// Words from the network, to be shown: short and without tricks.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

fn page(title: &str, words: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        "<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>Kuvert</title><style>:root{{color-scheme:light dark}}body{{font:17px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:90vh;margin:0 24px;text-align:center}}h1{{font-size:28px;margin:0 0 8px}}</style><main><h1>{}</h1><p>{}</p></main></html>",
        if sv() { "sv" } else { "en" },
        esc(title),
        esc(words)
    );
    let mut s = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n");
    let _ = write!(
        s,
        "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nReferrer-Policy: no-referrer\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s
}

#[derive(Deserialize)]
struct Answer {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    id_token: Option<String>,
}

impl Answer {
    fn tokens(&self) -> Tokens {
        Tokens {
            access: Zeroizing::new(self.access_token.clone()),
            refresh: self.refresh_token.clone().map(Zeroizing::new),
            expires: when::now() + self.expires_in.unwrap_or(3600),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The login is no longer valid: the user has to log in again.
    Over(String),
    /// Something passing, such as no network.
    Now(String),
}

impl Refused {
    fn words(self) -> String {
        match self {
            Self::Over(s) | Self::Now(s) => s,
        }
    }
}

async fn ask(url: &str, form: &[(&str, &str)]) -> Result<Answer, Refused> {
    let away = |_| Refused::Now(tr("Ingen kontakt med inloggningen.", "No contact with the login service.").into());
    let r = http().map_err(Refused::Now)?.post(url).form(form).send().await.map_err(away)?;
    let ok = r.status().is_success();
    let body = Zeroizing::new(r.text().await.map_err(away)?);
    if ok {
        return serde_json::from_str(&body).map_err(|_| Refused::Now(tr("Obegripligt svar.", "The answer made no sense.").into()));
    }
    // What went wrong, but never what was sent
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let word = |k: &str| v.get(k).and_then(|e| e.as_str()).map(plain).unwrap_or_default();
    let (code, more) = (word("error"), word("error_description"));
    let more = more.lines().next().unwrap_or_default().to_string();
    match code.as_str() {
        "invalid_grant" | "interaction_required" => {
            Err(Refused::Over(tr("Inloggningen gäller inte längre. Logga in igen.", "The login is no longer valid. Log in again.").into()))
        }
        "invalid_client" | "unauthorized_client" | "invalid_request" => Err(Refused::Now(format!(
            "{} ({code}: {more})",
            tr("Klient-id:t godtogs inte. Kontrollera det under Inställningar.", "The client id was not accepted. Check it in Settings.")
        ))),
        _ => Err(Refused::Now(format!("{code} {more}").trim().to_string())),
    }
}

/// A new access token.
pub async fn refresh(provider: Provider, client: &Client, refresh: &str) -> Result<Tokens, Refused> {
    refresh_for(provider, client, refresh, provider.endpoints().scope).await
}

/// One for something else that the login was given leave to.
pub async fn refresh_for(provider: Provider, client: &Client, refresh: &str, scope: &str) -> Result<Tokens, Refused> {
    let ends = provider.endpoints();
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", client.client_id.trim())];
    if !client.client_secret.is_empty() {
        form.push(("client_secret", client.client_secret.trim()));
    }
    if provider == Provider::Microsoft {
        form.push(("scope", scope));
    }
    Ok(ask(&ends.token, &form).await?.tokens())
}

/// Tells the provider that the login is not to be used any more.
pub async fn revoke(provider: Provider, refresh: &str) {
    if let (Some(url), Ok(http)) = (provider.endpoints().revoke, http()) {
        let _ = http.post(url).form(&[("token", refresh)]).send().await;
    }
}

/// The address and name in an id token. It came straight from the provider
/// over TLS, which stands in for its signature (OpenID Connect 3.1.3.7).
fn identity(token: &str, client: &str, nonce: &str) -> Option<(String, String)> {
    let part = token.split('.').nth(1)?;
    let v: serde_json::Value = serde_json::from_slice(&B64.decode(part.trim_end_matches('=')).ok()?).ok()?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_str());
    if get("aud") != Some(client) || get("nonce") != Some(nonce) {
        return None;
    }
    let email = get("email").or(get("preferred_username")).filter(|e| crate::address::valid(e))?;
    Some((email.to_lowercase(), plain(get("name").unwrap_or_default())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_of_the_standard() {
        // RFC 7636, appendix B
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    async fn login(p: Provider) -> Login {
        Login::start(p, Client { client_id: "me".into(), client_secret: String::new() }, Some("a@b.se"), false).await.unwrap()
    }

    #[tokio::test]
    async fn only_the_right_answer_counts() {
        let l = login(Provider::Google).await;
        assert!(l.url.contains("code_challenge_method=S256") && l.url.contains("login_hint=a%40b.se"));
        assert!(!l.url.contains(l.verifier.as_str()));
        let s = &l.state;
        assert!(l.read("GET /?code=x&state=wrong HTTP/1.1").is_none());
        assert!(l.read("GET /?code=x HTTP/1.1").is_none());
        assert!(l.read(&format!("POST /?code=x&state={s} HTTP/1.1")).is_none());
        assert!(l.read(&format!("GET /x?code=x&state={s} HTTP/1.1")).is_none());
        assert_eq!(*l.read(&format!("GET /?code=a%2Fb&state={s} HTTP/1.1")).unwrap().unwrap(), "a/b");
        assert!(l.read(&format!("GET /?error=access_denied&state={s} HTTP/1.1")).unwrap().is_err());
    }

    #[tokio::test]
    async fn the_browser_comes_back() {
        let l = login(Provider::Microsoft).await;
        assert!(l.redirect.starts_with("http://localhost:"));
        let (port, state) = (l.redirect.rsplit(':').next().unwrap().parse::<u16>().unwrap(), l.state.clone());
        let browser = tokio::spawn(async move {
            // First something else that happens to knock
            for (path, want) in [("/favicon.ico", "404"), (&*format!("/?state={state}&code=k"), "200")] {
                let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
                let mut answer = String::new();
                s.read_to_string(&mut answer).await.unwrap();
                assert!(answer.contains(want) && !answer.contains("code=k"), "{answer}");
            }
        });
        assert_eq!(*l.wait().await.unwrap(), "k");
        browser.await.unwrap();
    }

    #[test]
    fn who_it_is() {
        let token = |v: &str| format!("h.{}.s", B64.encode(v));
        let good = token(r#"{"aud":"me","nonce":"n","email":"Anna@Example.com","name":"Anna"}"#);
        assert_eq!(identity(&good, "me", "n"), Some(("anna@example.com".into(), "Anna".into())));
        assert!(identity(&good, "you", "n").is_none() && identity(&good, "me", "m").is_none());
        let hotmail = token(r#"{"aud":"me","nonce":"n","preferred_username":"a@hotmail.com"}"#);
        assert_eq!(identity(&hotmail, "me", "n").unwrap().0, "a@hotmail.com");
        assert!(identity(&token(r#"{"aud":"me","nonce":"n","email":"a@b.se\r\nX: y"}"#), "me", "n").is_none());
        assert!(identity("x", "me", "n").is_none());
    }

    #[test]
    fn the_page_is_only_words() {
        assert!(page("a", "<script>").contains("&lt;script&gt;"));
    }
}
