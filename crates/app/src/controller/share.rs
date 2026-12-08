//! Shared projects in the window: "Поделиться" for a project of the user's
//! own and "Подключить общий проект" for someone else's. The calls run on
//! the sync thread; their answers come back here.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use devnotes_core::Role;
use devnotes_core::project::is_shared;
use devnotes_core::selectors::Scope;
use devnotes_core::share::{looks_like_email, spreadsheet_id_from_link};
use slint::ComponentHandle;

use super::sync::on_ui_thread;
use super::{App, set_clipboard, with_app};
use crate::{AppState, AppWindow, strings};

/// Shared projects are read this often while the window is on screen…
const POLL_VISIBLE: Duration = Duration::from_secs(60);
/// …and this often while it is minimized.
const POLL_MINIMIZED: Duration = Duration::from_secs(5 * 60);

pub(super) fn install(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    let state = ui.global::<AppState>();
    let weak: Weak<RefCell<App>> = Rc::downgrade(app);
    macro_rules! on {
        ($setter:ident, $method:ident) => {{
            let weak = weak.clone();
            state.$setter(move || with_app(&weak, App::$method));
        }};
    }
    on!(on_open_share, open_share);
    on!(on_open_join, open_join);
    on!(on_close_share, close_share);
    on!(on_share_submit, share_submit);
    on!(on_join_submit, join_submit);
    on!(on_copy_share_link, copy_share_link);
}

impl App {
    /// The project "Поделиться" applies to: the open project, if it is the
    /// user's own and a spreadsheet is connected.
    pub(super) fn shareable_project(&self) -> Option<&devnotes_core::Project> {
        self.credentials.as_ref()?;
        let Scope::Project(id) = &self.scope else {
            return None;
        };
        self.projects
            .iter()
            .find(|p| &p.id == id && !p.removed && p.role == Role::Owner)
    }

    /// How often the sync reads the spreadsheet on its own: only while
    /// there is a shared project, whose changes this computer cannot know of.
    pub(super) fn update_poll(&mut self) {
        let Some(engine) = &self.engine else { return };
        let has_shared = self.projects.iter().any(|p| !p.removed && is_shared(p));
        let minimized = self.ui().is_some_and(|ui| ui.window().is_minimized());
        let every = match (has_shared, minimized) {
            (false, _) => None,
            (true, false) => Some(POLL_VISIBLE),
            (true, true) => Some(POLL_MINIMIZED),
        };
        if every != self.poll_every {
            engine.poll_every(every);
            self.poll_every = every;
        }
    }

    fn open_share_dialog(&self, mode: i32) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_share_mode(mode);
        state.set_share_error("".into());
        state.set_share_busy(false);
        state.set_share_link("".into());
        state.set_share_open(true);
    }

    pub(super) fn open_share(&mut self) {
        let Some(name) = self.shareable_project().map(|p| p.name.clone()) else {
            return;
        };
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_share_project_name(name.into());
            state.set_share_email("".into());
        }
        self.open_share_dialog(0);
    }

    fn open_join(&mut self) {
        if self.credentials.is_none() {
            return;
        }
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_join_link("".into());
        }
        self.open_share_dialog(1);
    }

    fn close_share(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if !state.get_share_busy() {
            state.set_share_open(false);
        }
    }

    fn set_share_busy(&self, text: &str) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_share_error("".into());
        state.set_share_busy_text(text.into());
        state.set_share_busy(!text.is_empty());
    }

    fn share_failed(&self, message: &str) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_share_busy(false);
        state.set_share_error(message.into());
    }

    fn share_submit(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if state.get_share_busy() {
            return;
        }
        let email = state.get_share_email().trim().to_owned();
        if !looks_like_email(&email) {
            self.share_failed(strings::BAD_EMAIL);
            return;
        }
        let (Some(engine), Some(project)) = (&self.engine, self.shareable_project()) else {
            return;
        };
        let project_id = project.id.clone();
        state.set_share_link("".into());
        self.set_share_busy(strings::SHARING);
        let shown = email.clone();
        engine.share(&project_id, &email, move |result| {
            on_ui_thread(move |app| app.share_finished(&shown, result));
        });
    }

    fn share_finished(&mut self, email: &str, result: Result<String, String>) {
        match result {
            Ok(link) => {
                tracing::info!("project shared");
                self.set_share_busy("");
                if let Some(ui) = self.ui() {
                    let state = ui.global::<AppState>();
                    state.set_share_link(link.into());
                    state.set_share_email("".into());
                }
                self.show_toast(&strings::shared_with(email), Vec::new());
            }
            Err(message) => self.share_failed(&message),
        }
    }

    fn join_submit(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        if state.get_share_busy() {
            return;
        }
        let link = state.get_join_link().trim().to_owned();
        if spreadsheet_id_from_link(&link).is_none() {
            self.share_failed(strings::BAD_LINK);
            return;
        }
        let Some(engine) = &self.engine else { return };
        self.set_share_busy(strings::JOINING);
        engine.join(&link, move |result| {
            on_ui_thread(move |app| app.join_finished(result));
        });
    }

    fn join_finished(&mut self, result: Result<devnotes_core::Project, String>) {
        match result {
            Ok(project) => {
                tracing::info!("shared project connected");
                self.set_share_busy("");
                if let Some(ui) = self.ui() {
                    ui.global::<AppState>().set_share_open(false);
                }
                // The project row is in the database already; its notes
                // follow with the pull the sync makes now.
                self.sync_external();
                self.select_scope(4, &project.id);
                self.show_toast(&strings::joined(&project.name), Vec::new());
            }
            Err(message) => self.share_failed(&message),
        }
    }

    fn copy_share_link(&mut self) {
        let Some(ui) = self.ui() else { return };
        let link = ui.global::<AppState>().get_share_link().to_string();
        match set_clipboard(&link) {
            Ok(()) => self.show_toast(strings::LINK_COPIED, Vec::new()),
            Err(err) => {
                tracing::error!("clipboard: {err}");
                self.show_toast(strings::COPY_FAILED, Vec::new());
            }
        }
    }
}
