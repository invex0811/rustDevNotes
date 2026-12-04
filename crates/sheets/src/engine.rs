//! Background sync: a thread with its own database connection and a small
//! async runtime. The window tells it about local changes and asks it to
//! refresh; it reports its state and when the database changed.

use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use devnotes_core::{Project, Timestamp};
use devnotes_store::{META_LAST_PULL, Store};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use crate::client::{Api, Client, SyncError};
use crate::credentials::Credentials;
use crate::{shared, sync};

/// Changes are sent this long after the last one, in one batch.
pub const PUSH_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncState {
    /// Everything is in the spreadsheet.
    Synced,
    /// Changes are waiting or being sent.
    Saving,
    /// No network; changes wait in the database.
    Offline,
    /// The script or Google refused. The text is for the person.
    Error(String),
    /// The script in the spreadsheet is older than this program needs.
    OldScript,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    State(SyncState),
    /// The database was changed by the sync: the window reloads it.
    DataChanged,
}

/// Gets the result of a call on the sync thread: the value, or the text for
/// the person.
pub type Reply<T> = Box<dyn FnOnce(Result<T, String>) + Send>;

enum Command {
    Changed,
    Refresh {
        full: bool,
    },
    Flush(Reply<()>),
    /// Read the spreadsheet this often, besides the other times; `None` stops.
    Poll(Option<Duration>),
    Share {
        project_id: String,
        email: String,
        reply: Reply<String>,
    },
    Join {
        link: String,
        reply: Reply<Project>,
    },
    Stop,
}

pub struct Engine {
    commands: mpsc::UnboundedSender<Command>,
    thread: Option<JoinHandle<()>>,
    /// Gets a message when the sync thread ends.
    finished: std_mpsc::Receiver<()>,
}

impl Engine {
    /// Starts syncing the database at `db_path` with the web app.
    pub fn start(
        db_path: PathBuf,
        credentials: &Credentials,
        notify: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (url, key) = (credentials.url.clone(), credentials.key.clone());
        Self::start_with(db_path, move || Client::new(&url, &key), notify)
    }

    /// Like [`Engine::start`] with any [`Api`], made on the sync thread.
    pub fn start_with<A: Api + 'static>(
        db_path: PathBuf,
        make_api: impl FnOnce() -> Result<A, SyncError> + Send + 'static,
        notify: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (done, finished) = std_mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("sync".to_owned())
            .spawn(move || {
                let _done = Finished(done);
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .enable_io()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        tracing::error!("sync runtime: {err}");
                        return;
                    }
                };
                let store = match Store::open(&db_path) {
                    Ok(store) => store,
                    Err(err) => {
                        tracing::error!("sync database: {err}");
                        notify(Event::State(SyncState::Error(format!(
                            "Не открывается база: {err}"
                        ))));
                        return;
                    }
                };
                let api = match make_api() {
                    Ok(api) => api,
                    Err(err) => {
                        notify(Event::State(SyncState::Error(err.user_message())));
                        return;
                    }
                };
                let worker = Worker {
                    api,
                    store,
                    notify: Box::new(notify),
                    state: None,
                };
                runtime.block_on(worker.run(receiver));
            })
            .ok();
        if thread.is_none() {
            tracing::error!("the sync thread did not start");
        }
        Self {
            commands,
            thread,
            finished,
        }
    }

    /// A local change was saved: send it soon.
    pub fn changed(&self) {
        let _ = self.commands.send(Command::Changed);
    }

    /// Send what is queued and read the spreadsheet; `full` reads every note.
    pub fn refresh(&self, full: bool) {
        let _ = self.commands.send(Command::Refresh { full });
    }

    /// Sends everything queued now; `done` gets the result on the sync thread.
    pub fn flush_with(&self, done: impl FnOnce(Result<(), String>) + Send + 'static) {
        if let Err(mpsc::error::SendError(Command::Flush(done))) =
            self.commands.send(Command::Flush(Box::new(done)))
        {
            done(Err(STOPPED.to_owned()));
        }
    }

    /// Reads the spreadsheet every `every` besides the other times (shared
    /// projects change without this computer knowing); `None` stops it.
    pub fn poll_every(&self, every: Option<Duration>) {
        let _ = self.commands.send(Command::Poll(every));
    }

    /// Gives `email` access to the project's spreadsheet; the reply carries
    /// the link to send to that person.
    pub fn share(
        &self,
        project_id: &str,
        email: &str,
        reply: impl FnOnce(Result<String, String>) + Send + 'static,
    ) {
        let command = Command::Share {
            project_id: project_id.to_owned(),
            email: email.to_owned(),
            reply: Box::new(reply),
        };
        if let Err(mpsc::error::SendError(Command::Share { reply, .. })) =
            self.commands.send(command)
        {
            reply(Err(STOPPED.to_owned()));
        }
    }

    /// Adds someone else's project by the link to its spreadsheet, then
    /// reads its notes.
    pub fn join(&self, link: &str, reply: impl FnOnce(Result<Project, String>) + Send + 'static) {
        let command = Command::Join {
            link: link.to_owned(),
            reply: Box::new(reply),
        };
        if let Err(mpsc::error::SendError(Command::Join { reply, .. })) =
            self.commands.send(command)
        {
            reply(Err(STOPPED.to_owned()));
        }
    }

    /// Sends everything queued now and waits for the answer.
    pub fn flush(&self, timeout: Duration) -> Result<(), String> {
        let (reply, answer) = std_mpsc::channel();
        self.flush_with(move |result| {
            let _ = reply.send(result);
        });
        answer
            .recv_timeout(timeout)
            .unwrap_or_else(|_| Err("Google не ответил вовремя".to_owned()))
    }
}

const STOPPED: &str = "синхронизация остановлена";

/// Sleeps until `at`, or forever without it.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// How long dropping the engine waits for a call to Google under way.
const STOP_WAIT: Duration = Duration::from_secs(3);

impl Drop for Engine {
    /// Stops the thread. A call to Google under way is waited for up to
    /// [`STOP_WAIT`]; after that the thread is left to finish on its own
    /// (its changes stay queued in the database).
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if self.finished.recv_timeout(STOP_WAIT).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

/// Tells the engine the thread ended, however it ends.
struct Finished(std_mpsc::Sender<()>);

impl Drop for Finished {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

struct Worker<A> {
    api: A,
    store: Store,
    notify: Box<dyn Fn(Event) + Send>,
    state: Option<SyncState>,
}

impl<A: Api> Worker<A> {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let first_pull = self.store.meta(META_LAST_PULL).ok().flatten().is_none();
        let mut push_at = self.sync_now(first_pull).await;
        let mut poll_every: Option<Duration> = None;
        let mut pull_at: Option<Instant> = None;
        loop {
            let push_wait = until(push_at);
            let pull_wait = until(pull_at);
            tokio::select! {
                command = commands.recv() => match command {
                    None | Some(Command::Stop) => break,
                    Some(Command::Changed) => {
                        // The window says so after any edit; only a queued
                        // change needs a push.
                        if self.store.outbox_len().unwrap_or(0) > 0 {
                            self.set_state(SyncState::Saving);
                            push_at = Some(Instant::now() + PUSH_DELAY);
                        }
                    }
                    Some(Command::Refresh { full }) => {
                        push_at = self.sync_now(full).await;
                        pull_at = poll_every.map(|every| Instant::now() + every);
                    }
                    Some(Command::Flush(reply)) => {
                        let result = self.push_all().await;
                        push_at = self.next_push();
                        reply(result.map_err(|err| err.user_message()));
                    }
                    Some(Command::Poll(every)) => {
                        if every != poll_every {
                            poll_every = every;
                            pull_at = every.map(|every| Instant::now() + every);
                        }
                    }
                    Some(Command::Share { project_id, email, reply }) => {
                        let result = self.share(&project_id, &email).await;
                        push_at = self.next_push();
                        reply(result);
                    }
                    Some(Command::Join { link, reply }) => {
                        let result = self.join(&link).await;
                        push_at = self.next_push();
                        reply(result);
                    }
                },
                () = push_wait => {
                    let _ = self.push_all().await;
                    push_at = self.next_push();
                }
                () = pull_wait => {
                    push_at = self.sync_now(false).await;
                    pull_at = poll_every.map(|every| Instant::now() + every);
                }
            }
        }
    }

    /// The project row must be in the sheet first: send the queue, then ask.
    async fn share(&mut self, project_id: &str, email: &str) -> Result<String, String> {
        self.push_all().await.map_err(|err| err.user_message())?;
        match shared::share_project(&self.api, &self.store, project_id, email).await {
            Ok(link) => {
                (self.notify)(Event::DataChanged);
                Ok(link)
            }
            Err(err) => Err(self.call_failed(err)),
        }
    }

    async fn join(&mut self, link: &str) -> Result<Project, String> {
        let project = match shared::connect_project(&self.api, &self.store, link).await {
            Ok(project) => project,
            Err(err) => return Err(self.call_failed(err)),
        };
        (self.notify)(Event::DataChanged);
        // Its notes: a full pull, so nothing older than the last pull is
        // missed.
        self.sync_now(true).await;
        Ok(project)
    }

    /// A call the person asked for failed: the text for them. An old script
    /// or no network also shows on the indicator.
    fn call_failed(&mut self, err: sync::Error) -> String {
        tracing::warn!("call: {err}");
        match &err {
            sync::Error::Sync(sync_err)
                if sync_err.is_offline() || matches!(sync_err, SyncError::OldScript { .. }) =>
            {
                self.failed(&err);
                sync_err.user_message()
            }
            sync::Error::Sync(sync_err) => sync_err.user_message(),
            sync::Error::Store(store_err) => format!("Ошибка базы: {store_err}"),
        }
    }

    /// Push, then pull. Returns when to push next.
    async fn sync_now(&mut self, full: bool) -> Option<Instant> {
        if self.push_all().await.is_ok() {
            match sync::pull(&self.api, &mut self.store, full).await {
                Ok(report) => {
                    if report.changed {
                        (self.notify)(Event::DataChanged);
                    }
                    if !report.unavailable.is_empty() {
                        tracing::warn!("projects unavailable: {:?}", report.unavailable);
                    }
                    self.settled_state();
                }
                Err(err) => self.failed(&err),
            }
        }
        self.next_push()
    }

    /// Sends the queue in batches until it is empty or a send fails.
    async fn push_all(&mut self) -> Result<(), SyncError> {
        loop {
            let waiting = self.store.outbox_len().unwrap_or(0);
            if waiting == 0 {
                self.settled_state();
                return Ok(());
            }
            self.set_state(SyncState::Saving);
            match sync::push(&self.api, &mut self.store).await {
                Ok(report) => {
                    if report.changed {
                        (self.notify)(Event::DataChanged);
                    }
                    if let Some(reason) = report.failed.first() {
                        tracing::warn!("push: {} not written: {reason}", report.failed.len());
                        let message = format!("Не всё записалось в таблицу: {reason}");
                        self.set_state(SyncState::Error(message.clone()));
                        return Err(SyncError::Script {
                            code: "partial".to_owned(),
                            message,
                        });
                    }
                    if report.sent == 0 {
                        // Nothing left that can be sent now.
                        self.settled_state();
                        return Ok(());
                    }
                }
                Err(err) => {
                    let err = match err {
                        sync::Error::Sync(err) => err,
                        sync::Error::Store(err) => SyncError::BadResponse(err.to_string()),
                    };
                    self.failed(&sync::Error::Sync(err.clone()));
                    return Err(err);
                }
            }
        }
    }

    fn next_push(&self) -> Option<Instant> {
        let next = self.store.outbox_next_attempt().ok().flatten()?;
        let wait = next.unix_millis() - Timestamp::now().unix_millis();
        let wait = Duration::from_millis(u64::try_from(wait).unwrap_or(0));
        Some(Instant::now() + wait.max(PUSH_DELAY))
    }

    fn failed(&mut self, err: &sync::Error) {
        tracing::warn!("sync: {err}");
        let state = match err {
            sync::Error::Sync(err) if err.is_offline() => SyncState::Offline,
            sync::Error::Sync(SyncError::OldScript { .. }) => SyncState::OldScript,
            sync::Error::Sync(err) => SyncState::Error(err.user_message()),
            sync::Error::Store(err) => SyncState::Error(format!("Ошибка базы: {err}")),
        };
        self.set_state(state);
    }

    fn settled_state(&mut self) {
        let waiting = self.store.outbox_len().unwrap_or(0);
        self.set_state(if waiting == 0 {
            SyncState::Synced
        } else {
            SyncState::Saving
        });
    }

    fn set_state(&mut self, state: SyncState) {
        if self.state.as_ref() != Some(&state) {
            (self.notify)(Event::State(state.clone()));
            self.state = Some(state);
        }
    }
}
