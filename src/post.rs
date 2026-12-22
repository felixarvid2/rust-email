//! Between the window and the engine: opens the mail on disk, runs the
//! engine, and passes on what each of them says.

use std::sync::{Arc, Mutex};

use cosmic::iced::futures::channel::mpsc::Sender;
use futures::{SinkExt as _, Stream};
use kuvert_core::config::{self, Client};
use kuvert_core::engine::{Command, Engine};
use kuvert_core::oauth::LoggedIn;
use kuvert_core::secrets::Secrets;
use kuvert_core::store::{Account, Store};
use kuvert_core::{files, tr};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::app::Message;

/// Something that can only be handed over once, in a message.
pub struct Parcel<T>(Arc<Mutex<Option<T>>>);

impl<T> Parcel<T> {
    pub fn new(t: T) -> Self {
        Self(Arc::new(Mutex::new(Some(t))))
    }

    pub fn open(&self) -> Option<T> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }
}

impl<T> Clone for Parcel<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

/// Without what is in it: that may be a login.
impl<T> std::fmt::Debug for Parcel<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Parcel")
    }
}

pub enum Job {
    Add(LoggedIn, Client),
    Start(Account, Client),
    Tell(i64, Command),
    All(Command),
    Remove(Account),
}

#[derive(Clone)]
pub struct Post {
    pub store: Store,
    jobs: UnboundedSender<Job>,
}

impl Post {
    pub fn job(&self, j: Job) {
        let _ = self.jobs.send(j);
    }

    /// There is something in the line for these accounts.
    pub fn work(&self, accounts: impl IntoIterator<Item = i64>) {
        for a in accounts {
            self.job(Job::Tell(a, Command::Work));
        }
    }
}

/// From the start of the program to its end.
pub fn run() -> impl Stream<Item = Message> {
    cosmic::iced::stream::channel(200, async move |mut out: Sender<Message>| {
        let (store, put_aside, secrets) = match open().await {
            Ok(v) => v,
            Err(e) => {
                let _ = out.send(Message::Locked(e)).await;
                return;
            }
        };
        let (mut engine, mut events) = Engine::new(store.clone(), secrets);
        let (tx, mut jobs) = unbounded_channel();
        if out.send(Message::Ready(Parcel::new(Post { store, jobs: tx }), put_aside)).await.is_err() {
            return;
        }
        loop {
            let m = tokio::select! {
                j = jobs.recv() => match j {
                    None => return,
                    Some(Job::Add(l, c)) => Message::Added(engine.add(l, c).await),
                    Some(Job::Start(a, c)) => { engine.start(a, c); continue }
                    Some(Job::Tell(a, c)) => { engine.tell(a, c); continue }
                    Some(Job::All(c)) => { engine.tell_all(&c); continue }
                    Some(Job::Remove(a)) => Message::Removed(engine.remove(&a).await),
                },
                Some(e) = events.recv() => Message::Engine(e),
            };
            if out.send(m).await.is_err() {
                return;
            }
        }
    })
}

async fn open() -> Result<(Store, bool, Secrets), String> {
    let secrets = Secrets::open().await?;
    let key = secrets.database_key().await?;
    let opened = tokio::task::spawn_blocking(move || {
        files::sweep();
        let dir = config::data_dir();
        config::private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Store::open(&dir.join("mail.db"), &key)
    });
    let (store, put_aside) =
        opened.await.map_err(|_| tr("Mejlen på disken gick inte att öppna.", "The mail on disk could not be opened.").to_string())??;
    Ok((store, put_aside, secrets))
}
