//! Between the window and the engine: opens the mail on disk, runs the
//! engine, and passes on what each of them says.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cosmic::iced::futures::channel::mpsc::Sender;
use futures::{SinkExt as _, Stream};
use kuvert_core::config::{self, Client};
use kuvert_core::engine::{Command, Engine, Event};
use kuvert_core::oauth::LoggedIn;
use kuvert_core::query::Query;
use kuvert_core::secrets::Secrets;
use kuvert_core::store::{Account, Store};
use kuvert_core::{files, paper, tr};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::watch;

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
    /// So many searches at the servers have ended.
    searched: watch::Receiver<u64>,
}

impl Post {
    pub fn job(&self, j: Job) {
        let _ = self.jobs.send(j);
    }

    /// Looks at the servers too, for what is not on this computer. One that
    /// does not answer is not waited for.
    pub async fn search(&self, accounts: &[i64], q: &Query) {
        let mut done = self.searched.clone();
        let until = *done.borrow_and_update() + accounts.len() as u64;
        for a in accounts {
            self.job(Job::Tell(*a, Command::Search(Box::new(q.clone()))));
        }
        let _ = tokio::time::timeout(Duration::from_secs(12), done.wait_for(|n| *n >= until)).await;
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
        // What an older version did not write down, and then what is in files
        // that come. Without haste: it is only needed to search
        let quiet = store.clone();
        let (came, coming) = std::sync::mpsc::sync_channel::<()>(1);
        std::thread::spawn(move || {
            while matches!(quiet.name_files(), Ok(true)) {
                std::thread::sleep(Duration::from_millis(30));
            }
            loop {
                while matches!(quiet.read_papers(paper::apart), Ok(true)) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if coming.recv().is_err() {
                    return;
                }
            }
        });
        let (mut engine, mut events) = Engine::new(store.clone(), secrets);
        let (tx, mut jobs) = unbounded_channel();
        let (ended, searched) = watch::channel(0);
        if out.send(Message::Ready(Parcel::new(Post { store, jobs: tx, searched }), put_aside)).await.is_err() {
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
                Some(e) = events.recv() => {
                    if matches!(e, Event::Changed | Event::Body(_) | Event::New(_)) {
                        let _ = came.try_send(());
                    }
                    if matches!(e, Event::Searched(..)) {
                        ended.send_modify(|n| *n += 1);
                    }
                    Message::Engine(e)
                }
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
        Store::open(&dir.join("mail.db"), &key).inspect(|s| files::sweep_pasted(|d| s.0.has_file(d)))
    });
    let (store, put_aside) =
        opened.await.map_err(|_| tr("Mejlen på disken gick inte att öppna.", "The mail on disk could not be opened.").to_string())??;
    Ok((store, put_aside, secrets))
}
