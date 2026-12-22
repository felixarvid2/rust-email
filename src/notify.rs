//! Notifications from the desktop, and what is pressed in them.

use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt as _;
use kuvert_core::tr;
use zbus::zvariant::Value;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app: &str,
        replaces: u32,
        icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire: i32,
    ) -> zbus::Result<u32>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn activation_token(&self, id: u32, token: String) -> zbus::Result<()>;
}

/// What was pressed. With a token the window may come forward.
#[derive(Debug, Clone)]
pub enum Pressed {
    Open(Option<String>),
    /// One of the others, by its name.
    Other(&'static str),
}

/// Shows it, and waits for a press on it.
pub async fn show(title: String, body: String, others: Vec<(&'static str, &'static str)>) -> Option<Pressed> {
    // The body may be read as markup, and a stranger wrote it
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let conn = zbus::Connection::session().await.ok()?;
    let n = NotificationsProxy::new(&conn).await.ok()?;
    let mut pressed = n.receive_action_invoked().await.ok()?;
    let mut closed = n.receive_notification_closed().await.ok()?;
    let mut tokens = n.receive_activation_token().await.ok()?;
    let hints = HashMap::from([("desktop-entry", Value::from("se.kuvert.Kuvert")), ("category", Value::from("email.arrived"))]);
    let mut actions = vec!["default", tr("Öppna", "Open")];
    actions.extend(others.iter().flat_map(|(name, words)| [*name, *words]));
    let id = n.notify("Kuvert", 0, "se.kuvert.Kuvert", &title, &body, &actions, hints, -1).await.ok()?;
    let mut token = None;
    let wait = async {
        loop {
            tokio::select! {
                Some(s) = tokens.next() => {
                    if let Ok(a) = s.args() && a.id == id {
                        token = Some(a.token.clone());
                    }
                }
                Some(s) = pressed.next() => {
                    if let Ok(a) = s.args() && a.id == id {
                        let other = others.iter().find(|(name, _)| *name == a.action);
                        return Some(other.map_or(Pressed::Open(token), |(name, _)| Pressed::Other(name)));
                    }
                }
                Some(s) = closed.next() => {
                    if s.args().is_ok_and(|a| a.id == id) {
                        return None;
                    }
                }
                else => return None,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(3600), wait).await.ok().flatten()
}
