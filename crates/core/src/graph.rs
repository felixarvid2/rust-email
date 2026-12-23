//! Sending through Microsoft Graph. Many of the Outlook accounts made in 2026
//! may read their mail in a program, but not send it with SMTP; the server
//! says "SmtpClientAuthentication is disabled for the Mailbox".

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::compose::Built;
use crate::oauth;
use crate::secrets::Secret;
use crate::tr;

/// What the server takes in one request.
const MOST: usize = 4_000_000;

#[derive(Debug, PartialEq)]
pub enum Failed {
    /// It has not gone, and may be tried again.
    Later(String),
    /// The token does not do for it.
    Login,
    Stop(String),
    /// Nobody knows whether it went.
    Lost,
}

/// Whether the account has no SMTP, by what the server said.
pub fn is_needed(answer: &str) -> bool {
    answer.to_ascii_lowercase().contains("smtpclientauthentication is disabled")
}

/// What cannot go this way, before anything is sent.
pub fn refusal(b: &Built) -> Option<String> {
    let words = if hidden(b) {
        // The server goes by the lines in the message, and nowhere does it say
        // what it does with a line of hidden ones
        tr(
            "Microsoft låter inte det här kontot skicka dolda kopior från andra program. Skicka ett mejl till var och en i stället.",
            "Microsoft does not let this account send blind copies from other programs. Send one message to each of them instead.",
        )
    } else if b.raw.len().div_ceil(3) * 4 > MOST {
        tr("Mejlet är för stort: det här kontot kan skicka högst 3 MB.", "The message is too large: this account can send 3 MB at most.")
    } else {
        return None;
    };
    Some(words.into())
}

/// Whether somebody gets it without being named in it.
fn hidden(b: &Built) -> bool {
    let Some(m) = mail_parser::MessageParser::default().parse_headers(&b.raw) else { return true };
    let named: Vec<String> =
        [m.to(), m.cc()].into_iter().flatten().flat_map(|a| a.iter()).filter_map(|a| a.address()).map(str::to_lowercase).collect();
    b.recipients.iter().any(|r| !named.contains(&r.to_lowercase()))
}

pub async fn send(url: &str, token: &Secret, b: &Built) -> Result<(), Failed> {
    let http = oauth::http().map_err(Failed::Later)?;
    let r = http
        .post(url)
        .bearer_auth(token.as_str())
        .header("Content-Type", "text/plain")
        .timeout(Duration::from_secs(60 + b.raw.len() as u64 / 20_000))
        .body(STANDARD.encode(&b.raw))
        .send()
        .await;
    let r = match r {
        Ok(r) => r,
        Err(e) if e.is_connect() => {
            return Err(Failed::Later(tr("Servern svarar inte", "The server does not answer").into()));
        }
        Err(_) => return Err(Failed::Lost),
    };
    let code = r.status().as_u16();
    if (200..300).contains(&code) {
        return Ok(());
    }
    let text = r.text().await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let why = v.pointer("/error/code").and_then(|m| m.as_str()).unwrap_or_default();
    let words = v.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or_default();
    let words = format!("{code} {}", crate::address::clean(words).chars().take(300).collect::<String>()).trim().to_string();
    Err(match code {
        401 => Failed::Login,
        // The others have reasons that no login helps against, such as an
        // account that has to be verified first
        403 if ["ErrorAccessDenied", "Authorization_RequestDenied"].contains(&why) => Failed::Login,
        // Asked to wait, or not taken in at all
        429 | 503 => Failed::Later(words),
        // It broke in the middle of it
        500..=599 => Failed::Lost,
        _ => Failed::Stop(words),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Address;
    use crate::compose::Draft;

    #[test]
    fn what_cannot_go() {
        let me = Address::new("Sam", "sam@hotmail.example");
        let d = Draft { to: "Bo <Bo@example.net>".into(), cc: "eva@example.net".into(), body: "Hej".into(), ..Draft::default() };
        assert_eq!(refusal(&d.build(&me).unwrap()), None);
        let mut hidden = d.build(&me).unwrap();
        hidden.recipients.push("dold@example.net".into());
        assert!(refusal(&hidden).is_some());
        let mut large = d.build(&me).unwrap();
        large.raw.resize(3_100_000, b'x');
        assert!(refusal(&large).is_some());
        assert!(is_needed("535 5.7.139 Authentication unsuccessful, SmtpClientAuthentication is disabled for the Mailbox. Visit x"));
        assert!(!is_needed("535 5.7.3 Authentication unsuccessful"));
    }
}
