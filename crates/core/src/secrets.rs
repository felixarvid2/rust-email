//! Logins and the key to the mail on disk, in the desktop's keyring (Secret
//! Service: gnome-keyring in the LFS build). There is no file to fall back
//! on: without a keyring nothing is remembered, and the user is told.

use std::collections::HashMap;

use oo7::Keyring;
use zeroize::Zeroizing;

use crate::tr;

pub type Secret = Zeroizing<String>;

const APP: &str = "se.kuvert.Kuvert";

#[derive(Clone)]
pub enum Secrets {
    Keyring(std::sync::Arc<Keyring>),
    #[cfg(any(test, feature = "test-server"))]
    Memory(std::sync::Arc<std::sync::Mutex<HashMap<String, String>>>),
}

fn explain(e: &oo7::Error) -> String {
    if e.to_string().contains("dismissed") {
        return tr("Nyckelringen är låst. Lås upp den för att läsa mejlen.", "The keyring is locked. Unlock it to read the mail.").into();
    }
    format!(
        "{} ({e})",
        tr(
            "Nyckelringen svarar inte, så inloggningen kan inte sparas säkert. Kör gnome-keyring-daemon?",
            "The keyring does not answer, so the login cannot be kept safely. Is gnome-keyring-daemon running?"
        )
    )
}

impl Secrets {
    pub async fn open() -> Result<Self, String> {
        #[cfg(any(test, feature = "test-server"))]
        if (std::env::var_os("KUVERT_TEST_SERVER").is_some() && std::env::var_os("KUVERT_TEST_KEYRING").is_none()) || cfg!(test) {
            return Ok(Self::Memory(std::sync::Arc::default()));
        }
        let ring = Keyring::new().await.map_err(|e| explain(&e))?;
        ring.unlock().await.map_err(|e| explain(&e))?;
        Ok(Self::Keyring(ring.into()))
    }

    fn attributes(what: &str) -> HashMap<&str, &str> {
        HashMap::from([("app", APP), ("what", what)])
    }

    pub async fn get(&self, what: &str) -> Result<Option<Secret>, String> {
        match self {
            Self::Keyring(ring) => {
                let found = ring.search_items(&Self::attributes(what)).await.map_err(|e| explain(&e))?;
                let Some(item) = found.first() else { return Ok(None) };
                let s = item.secret().await.map_err(|e| explain(&e))?;
                Ok(String::from_utf8(s.as_bytes().to_vec()).ok().map(Zeroizing::new))
            }
            #[cfg(any(test, feature = "test-server"))]
            Self::Memory(m) => Ok(m.lock().unwrap().get(what).cloned().map(Zeroizing::new)),
        }
    }

    pub async fn set(&self, what: &str, label: &str, secret: &str) -> Result<(), String> {
        match self {
            Self::Keyring(ring) => {
                ring.create_item(label, &Self::attributes(what), oo7::Secret::text(secret), true).await.map_err(|e| explain(&e))?;
            }
            #[cfg(any(test, feature = "test-server"))]
            Self::Memory(m) => {
                let _ = label;
                m.lock().unwrap().insert(what.into(), secret.into());
            }
        }
        Ok(())
    }

    pub async fn remove(&self, what: &str) -> Result<(), String> {
        match self {
            Self::Keyring(ring) => ring.delete(&Self::attributes(what)).await.map_err(|e| explain(&e)),
            #[cfg(any(test, feature = "test-server"))]
            Self::Memory(m) => {
                m.lock().unwrap().remove(what);
                Ok(())
            }
        }
    }

    /// The key to the file with mail, made the first time.
    pub async fn database_key(&self) -> Result<Secret, String> {
        if let Some(k) = self.get("database").await?.filter(|k| k.len() == 64) {
            return Ok(k);
        }
        let key = Zeroizing::new(hex(&random::<32>()?));
        self.set("database", tr("Kuvert: nyckel till sparad mejl", "Kuvert: key to the mail on disk"), &key).await?;
        // Read back: a key that was not kept would lock the mail for ever
        match self.get("database").await? {
            Some(k) if *k == *key => Ok(k),
            _ => Err(tr("Nyckelringen sparade inte nyckeln.", "The keyring did not keep the key.").into()),
        }
    }
}

pub fn login_name(email: &str) -> String {
    format!("login:{}", email.to_lowercase())
}

pub fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}
