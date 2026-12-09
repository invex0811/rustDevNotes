//! The window's side of the Google Sheet sync: the indicator, the settings
//! dialog, connecting, moving local notes, disconnecting. The work with
//! Google runs on other threads; their results come back here.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use devnotes_core::labels::all_labels;
use devnotes_core::selectors::Scope;
use devnotes_sheets::sync as sheet_sync;
use devnotes_sheets::{Credentials, Engine, Event, META_SHEET_NAME, SyncState, validate_url};
use devnotes_store::{LOCAL_DB_FILE, Store};
use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;

use super::{App, search_text, set_clipboard, with_app};
use crate::{AppState, AppWindow, paths, strings};

/// Getting focus reads the spreadsheet at most this often.
const FOCUS_PULL_EVERY: Duration = Duration::from_secs(15);

thread_local! {
    /// The app, for results that arrive from other threads.
    static CURRENT: RefCell<Weak<RefCell<App>>> = const { RefCell::new(Weak::new()) };
}

/// Runs `f` on the app in the window's thread.
pub(super) fn on_ui_thread(f: impl FnOnce(&mut App) + Send + 'static) {
    let posted = slint::invoke_from_event_loop(move || {
        let weak = CURRENT.with(|current| current.borrow().clone());
        with_app(&weak, f);
    });
    if let Err(err) = posted {
        tracing::warn!("the window is gone: {err}");
    }
}

/// Wires the sync callbacks and the window's focus.
pub(super) fn install(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    CURRENT.with(|current| *current.borrow_mut() = Rc::downgrade(app));
    let state = ui.global::<AppState>();
    let weak = Rc::downgrade(app);
    macro_rules! on {
        ($setter:ident, $method:ident) => {{
            let weak = weak.clone();
            state.$setter(move || with_app(&weak, App::$method));
        }};
    }
    on!(on_sync_clicked, sync_clicked);
    on!(on_open_settings, open_settings);
    on!(on_close_settings, close_settings);
    on!(on_copy_script, copy_script);
    on!(on_show_connect, show_connect);
    on!(on_connect_submit, connect_submit);
    on!(on_refresh_now, refresh_now);
    on!(on_migrate_accept, migrate_accept);
    on!(on_migrate_later, migrate_later);
    on!(on_disconnect, disconnect);
    on!(on_disconnect_confirm, disconnect_confirm);
}

/// Reacts to the native window's events. Slint keeps one winit hook per
/// window, so `crate::window` owns it and passes the events here.
pub(super) fn window_event(app: &Weak<RefCell<App>>, event: &WindowEvent) {
    // "Обновление: при возврате фокуса в окно" (pull).
    if matches!(event, WindowEvent::Focused(true)) {
        with_app(app, App::window_focused);
    }
}

impl App {
    /// Starts the background sync when a spreadsheet is connected.
    pub(super) fn start_sync(&mut self) {
        self.sync_error.clear();
        self.sync_state = SyncState::Synced;
        // A new engine reads on its own only once told to.
        self.poll_every = None;
        if let Some(credentials) = &self.credentials {
            let engine = Engine::start(self.store.path().to_owned(), credentials, |event| {
                on_ui_thread(move |app| app.on_sync_event(event));
            });
            self.engine = Some(engine);
        }
        self.show_sync_state();
    }

    /// Stops the sync; queued changes get up to `wait` to go out.
    pub(super) fn stop_sync(&mut self, wait: Duration) {
        let Some(engine) = self.engine.take() else {
            return;
        };
        if self.store.outbox_len().unwrap_or(0) > 0
            && let Err(err) = engine.flush(wait)
        {
            tracing::warn!("queued changes stay for next time: {err}");
        }
    }

    /// A change was saved: the sync sends it soon.
    pub(super) fn nudge_sync(&self) {
        if let Some(engine) = &self.engine {
            engine.changed();
        }
    }

    fn on_sync_event(&mut self, event: Event) {
        if self.engine.is_none() {
            return;
        }
        match event {
            Event::DataChanged => self.sync_external(),
            Event::State(state) => {
                match &state {
                    SyncState::Error(message) => self.sync_error = message.clone(),
                    SyncState::OldScript => self.sync_error = strings::OLD_SCRIPT.to_owned(),
                    SyncState::Synced => {
                        self.sync_error.clear();
                        self.synced_at = Some(Instant::now());
                    }
                    _ => {}
                }
                self.sync_state = state;
                self.show_sync_state();
            }
        }
    }

    /// Minutes since the last finished sync, while the state is "synced".
    fn synced_minutes(&self) -> Option<u64> {
        let synced = self.engine.is_some() && self.sync_state == SyncState::Synced;
        synced
            .then_some(self.synced_at?)
            .map(|at| at.elapsed().as_secs() / 60)
    }

    /// Moves "Синхронизировано · N мин" on as time passes; called every
    /// second by the watch timer, writes only when the minute changes.
    pub(super) fn tick_sync_age(&mut self) {
        let minutes = self.synced_minutes();
        if minutes != self.sync_age_shown {
            self.show_sync_state();
        }
    }

    fn show_sync_state(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let minutes = self.synced_minutes();
        self.sync_age_shown = minutes;
        let (index, text) = match (&self.engine, &self.sync_state) {
            (None, _) => (0, strings::SYNC_LOCAL.to_owned()),
            (Some(_), SyncState::Synced) => (
                1,
                minutes.map_or_else(|| strings::SYNC_DONE.to_owned(), strings::synced_ago),
            ),
            (Some(_), SyncState::Saving) => (2, strings::SYNC_SAVING.to_owned()),
            (Some(_), SyncState::Offline) => (3, strings::SYNC_OFFLINE.to_owned()),
            (Some(_), SyncState::Error(_)) => (4, strings::SYNC_ERROR.to_owned()),
            (Some(_), SyncState::OldScript) => (4, strings::SYNC_ERROR.to_owned()),
        };
        state.set_sync_state(index);
        state.set_sync_text(text.into());
        state.set_sync_title(
            if self.engine.is_some() {
                strings::SYNC_TITLE_SHEET
            } else {
                strings::SYNC_TITLE_LOCAL
            }
            .into(),
        );
        state.set_sync_error(self.sync_error.as_str().into());
        state.set_script_outdated(self.engine.is_some() && self.sync_state == SyncState::OldScript);
        state.set_sheet_connected(self.credentials.is_some());
        let name = self
            .credentials
            .as_ref()
            .and_then(|_| self.store.meta(META_SHEET_NAME).ok().flatten())
            .unwrap_or_default();
        state.set_sheet_name(name.into());
        let url = self
            .credentials
            .as_ref()
            .map(|c| c.url.as_str())
            .unwrap_or_default();
        state.set_sheet_url(url.into());
    }

    fn window_focused(&mut self) {
        let Some(engine) = &self.engine else { return };
        if self
            .last_focus_pull
            .is_some_and(|at| at.elapsed() < FOCUS_PULL_EVERY)
        {
            return;
        }
        self.last_focus_pull = Some(Instant::now());
        engine.refresh(false);
    }

    /// The indicator: connect, see the error, or read the sheet again.
    pub(super) fn sync_clicked(&mut self) {
        match (&self.engine, &self.sync_state) {
            (Some(engine), state)
                if !matches!(state, SyncState::Error(_) | SyncState::OldScript) =>
            {
                engine.refresh(true)
            }
            _ => self.open_settings(),
        }
    }

    fn refresh_now(&mut self) {
        if let Some(engine) = &self.engine {
            engine.refresh(true);
        }
        self.close_settings();
    }

    // ---- settings dialog ----

    fn set_settings(&self, mode: i32) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_settings_mode(mode);
        state.set_settings_error("".into());
        state.set_settings_busy(false);
        state.set_disconnect_warning("".into());
        state.set_disconnect_forced(false);
        state.set_settings_open(true);
    }

    pub(super) fn open_settings(&mut self) {
        self.show_sync_state();
        self.set_settings(0);
    }

    fn close_settings(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if state.get_settings_busy() {
            return;
        }
        state.set_settings_open(false);
        // The key is not kept in the window longer than needed.
        state.set_connect_key("".into());
    }

    /// The key for the script code: the connected spreadsheet's, or one made
    /// for the spreadsheet about to be connected.
    fn script_key(&mut self) -> Option<String> {
        if let Some(credentials) = &self.credentials {
            return Some(credentials.key.clone());
        }
        if self.new_key.is_none() {
            match devnotes_sheets::generate_key() {
                Ok(key) => self.new_key = Some(key),
                Err(err) => tracing::error!("no random key: {err}"),
            }
        }
        self.new_key.clone()
    }

    /// Puts the made key into the empty key field of the connect form.
    fn fill_new_key(&mut self) {
        if self.credentials.is_some() {
            return;
        }
        let key = self.script_key();
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if let Some(key) = key
            && state.get_connect_key().trim().is_empty()
        {
            state.set_connect_key(key.into());
        }
    }

    fn copy_script(&mut self) {
        let key = self.script_key();
        let (script, done) = match &key {
            Some(key) => (
                devnotes_sheets::script_with_key(key),
                strings::SCRIPT_COPIED,
            ),
            None => (
                devnotes_sheets::SCRIPT.to_owned(),
                strings::SCRIPT_COPIED_NO_KEY,
            ),
        };
        match set_clipboard(&script) {
            Ok(()) => {
                self.fill_new_key();
                self.show_toast(done, Vec::new());
            }
            Err(err) => {
                tracing::error!("clipboard: {err}");
                self.show_toast(strings::COPY_FAILED, Vec::new());
            }
        }
    }

    fn show_connect(&mut self) {
        self.set_settings(1);
        self.fill_new_key();
    }

    fn connect_submit(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if state.get_settings_busy() {
            return;
        }
        let url = match validate_url(&state.get_connect_url()) {
            Ok(url) => url,
            Err(message) => {
                state.set_settings_error(message.into());
                return;
            }
        };
        let key = state.get_connect_key().trim().to_owned();
        if key.is_empty() {
            state.set_settings_error(strings::KEY_MISSING.into());
            return;
        }
        state.set_connect_url(url.as_str().into());
        state.set_settings_error("".into());
        state.set_settings_busy_text(strings::CONNECT_CHECKING.into());
        state.set_settings_busy(true);
        let data_dir = self.data_dir.clone();
        let account = paths::credential_account(&data_dir);
        let started = std::thread::Builder::new()
            .name("connect".to_owned())
            .spawn(move || {
                let result = devnotes_sheets::connect(&account, &url, &key, |sheet_id| {
                    data_dir.join(devnotes_store::sheet_db_file(sheet_id))
                });
                on_ui_thread(move |app| app.connect_finished(result));
            });
        if let Err(err) = started {
            state.set_settings_busy(false);
            state.set_settings_error(err.to_string().into());
        }
    }

    fn connect_finished(&mut self, result: Result<Credentials, String>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_settings_busy(false);
        let credentials = match result {
            Ok(credentials) => credentials,
            Err(message) => {
                tracing::warn!("connect failed: {message}");
                state.set_settings_error(message.into());
                return;
            }
        };
        let path = paths::database(&self.data_dir, Some(&credentials));
        let store = match Store::open(&path) {
            Ok(store) => store,
            Err(err) => {
                state.set_settings_error(format!("Не открывается база: {err}").into());
                return;
            }
        };
        state.set_connect_key("".into());
        self.new_key = None;
        self.replace_store(store);
        self.credentials = Some(credentials);
        self.start_sync();

        // Notes made before connecting: offer to move them.
        let local = Store::open(&self.data_dir.join(LOCAL_DB_FILE))
            .and_then(|local| sheet_sync::local_data(&local));
        match local {
            Ok(data) if !data.is_empty() => {
                self.set_settings(2);
                state.set_migrate_text(strings::migrate_question(data.notes, data.projects).into());
            }
            Ok(_) => {
                state.set_settings_open(false);
                self.show_toast(strings::CONNECTED, Vec::new());
            }
            Err(err) => {
                tracing::error!("local.db not read: {err}");
                state.set_settings_open(false);
                self.show_toast(strings::CONNECTED, Vec::new());
            }
        }
    }

    fn migrate_accept(&mut self) {
        let result = Store::open(&self.data_dir.join(LOCAL_DB_FILE))
            .and_then(|mut local| sheet_sync::migrate(&mut local, &mut self.store));
        match result {
            Ok(moved) => {
                tracing::info!(
                    notes = moved.notes,
                    projects = moved.projects,
                    "local notes moved"
                );
                if let Err(err) = self.reload_external() {
                    tracing::error!("reload after moving: {err}");
                }
                self.nudge_sync();
                self.close_settings();
                self.show_toast(&strings::migrated(moved.notes), Vec::new());
            }
            Err(err) => {
                tracing::error!("moving local notes failed: {err}");
                if let Some(ui) = self.ui() {
                    ui.global::<AppState>()
                        .set_settings_error(format!("Не получилось перенести: {err}").into());
                }
            }
        }
    }

    fn migrate_later(&mut self) {
        self.close_settings();
        self.show_toast(strings::CONNECTED, Vec::new());
    }

    // ---- disconnect ----

    fn disconnect(&mut self) {
        self.set_settings(3);
    }

    fn disconnect_confirm(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if state.get_settings_busy() {
            return;
        }
        let waiting = self.store.outbox_len().unwrap_or(0);
        let Some(engine) = &self.engine else {
            self.finish_disconnect();
            return;
        };
        if waiting == 0 || state.get_disconnect_forced() {
            self.finish_disconnect();
            return;
        }
        // First the queue goes out; the answer comes back here.
        state.set_settings_busy_text(strings::DISCONNECT_SENDING.into());
        state.set_settings_busy(true);
        engine.flush_with(|result| {
            on_ui_thread(move |app| app.disconnect_flushed(result));
        });
    }

    fn disconnect_flushed(&mut self, result: Result<(), String>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_settings_busy(false);
        let waiting = self.store.outbox_len().unwrap_or(0);
        match result {
            Ok(()) if waiting == 0 => self.finish_disconnect(),
            Ok(()) => {
                state.set_disconnect_warning(strings::unsent_changes(waiting, "").into());
                state.set_disconnect_forced(true);
            }
            Err(reason) => {
                state.set_disconnect_warning(strings::unsent_changes(waiting, &reason).into());
                state.set_disconnect_forced(true);
            }
        }
    }

    /// Forgets the spreadsheet: address and key, its database; back to
    /// `local.db`.
    fn finish_disconnect(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if let Err(err) =
            devnotes_sheets::credentials::delete(&paths::credential_account(&self.data_dir))
        {
            state.set_settings_error(err.to_string().into());
            return;
        }
        drop(self.engine.take());
        let old = self.store.path().to_owned();
        let local = match Store::open(&self.data_dir.join(LOCAL_DB_FILE)) {
            Ok(local) => local,
            Err(err) => {
                state.set_settings_error(format!("Не открывается local.db: {err}").into());
                return;
            }
        };
        self.replace_store(local);
        self.credentials = None;
        self.sync_error.clear();
        for suffix in ["", "-wal", "-shm"] {
            let mut file = old.clone().into_os_string();
            file.push(suffix);
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                // Still open (by `devnotes.exe mcp`): removed on next start.
                Err(err) => tracing::warn!(file = ?file, "not removed yet: {err}"),
            }
        }
        tracing::info!("spreadsheet disconnected");
        self.show_sync_state();
        state.set_settings_busy(false);
        state.set_settings_open(false);
        self.show_toast(strings::DISCONNECTED, Vec::new());
    }

    /// Switches the window to another database and shows its data.
    fn replace_store(&mut self, store: Store) {
        self.close_dialog();
        self.store = store;
        let loaded = (|| -> devnotes_store::Result<_> {
            Ok((
                self.store.load_notes()?,
                self.store.load_labels()?,
                self.store.load_projects()?,
                self.store.data_version()?,
            ))
        })();
        let (notes, custom_labels, projects, version) = match loaded {
            Ok(loaded) => loaded,
            Err(err) => {
                tracing::error!("failed to load the database: {err}");
                (Vec::new(), Vec::new(), Vec::new(), 0)
            }
        };
        self.haystacks = notes.iter().map(search_text).collect();
        self.by_id = notes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        self.notes = notes;
        self.labels = all_labels(&custom_labels);
        self.custom_labels = custom_labels;
        self.projects = projects;
        self.data_version = version;
        self.cards.clear();
        self.epoch += 1;
        self.selected.clear();
        self.undo_notes.clear();
        self.scope = Scope::All;
        self.quick_project = None;
        self.sync_selection_count();
        self.refresh();
        tracing::info!(database = %self.store.path().display(), notes = self.notes.len(), "database switched");
    }
}
