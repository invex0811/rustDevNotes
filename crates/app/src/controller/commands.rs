//! The command palette and the window-wide shortcuts: what each command of
//! [`crate::palette::COMMANDS`] does, the palette's lists and keys, and the
//! recently opened notes.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use devnotes_core::bugs::apply_bug_rules;
use devnotes_core::labels::{BUG, has_label};
use devnotes_core::selectors::{Query, Scope, active_project_ids, is_listed};
use devnotes_core::{Note, NoteEdit, Status, Timestamp};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use super::{App, label_color_index, note_title, project_name, status_index, with_app};
use crate::palette::{self, COMMANDS, CommandId, Hit, Marked, icon};
use crate::{AppState, AppWindow, PaletteRow, ShortcutLabels, strings};

/// Typing in the palette searches after this pause.
const DEBOUNCE: Duration = Duration::from_millis(120);
/// Notes the palette lists for a query.
const MAX_FOUND: usize = 20;
/// Notes kept in "недавние" (in `settings.json`).
pub(super) const MAX_RECENT: usize = 5;

// Rows of the palette's list, in px; `palette.slint` draws them this tall.
const LIST_PAD: f32 = 6.0;
const CAPTION_HEIGHT: f32 = 30.0;
const NOTE_HEIGHT: f32 = 54.0;
const SOLUTION_HEIGHT: f32 = 20.0;
const ITEM_HEIGHT: f32 = 40.0;

// Row kinds, as `palette.slint` reads them.
const KIND_CAPTION: i32 = 0;
const KIND_NOTE: i32 = 1;
const KIND_ITEM: i32 = 2;

/// Which list the palette shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PaletteMode {
    /// Notes and commands.
    Main,
    /// "Перейти к проекту…".
    Projects,
    /// Tab on a note: what can be done with it.
    Actions(String),
    Statuses(String),
    Labels(String),
}

/// What a row of the palette does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Note(String),
    Command(CommandId),
    Project(String),
    Action(NoteAction),
    Status(Status),
    Label(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteAction {
    Open,
    Status,
    Label,
    CopyAi,
    Archive,
}

pub(super) struct Palette {
    mode: PaletteMode,
    query: String,
    /// Parallel to the rows; `None` for a group caption.
    targets: Vec<Option<Target>>,
    index: Option<usize>,
    /// Typed text not searched yet (the pause has not passed).
    pending: bool,
}

/// Keys the palette's input passes on, as `palette.slint` numbers them.
mod key {
    pub const UP: i32 = 0;
    pub const DOWN: i32 = 1;
    pub const ENTER: i32 = 2;
    pub const TAB: i32 = 3;
    pub const ESCAPE: i32 = 4;
}

pub(super) fn install(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    let state = ui.global::<AppState>();
    let weak: Weak<RefCell<App>> = Rc::downgrade(app);

    // Decided at once (the window needs the answer), run when the app is free.
    {
        let weak = weak.clone();
        state.on_key_command(move |text, ctrl, shift, alt| {
            let Some(id) = palette::command_for_key(&text, ctrl, shift, alt) else {
                return false;
            };
            with_app(&weak, move |a| a.run_command(id));
            true
        });
    }
    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = weak.clone();
            state.$setter(move |$($arg),*| {
                with_app(&weak, move |$app: &mut App| $body);
            });
        }};
    }
    on!(on_open_palette, |a| a.run_command(CommandId::Palette));
    on!(on_palette_edited, |a, text| a.palette_edited(&text));
    on!(on_palette_key, |a, k| a.palette_key(k));
    on!(on_palette_activate, |a, row| a.palette_activate(row));
    on!(on_palette_actions, |a, row| a.palette_actions(row));
    on!(on_palette_close, |a| a.close_palette());

    let label = |id| SharedString::from(palette::shortcut_label(id));
    state.set_shortcuts(ShortcutLabels {
        palette: label(CommandId::Palette),
        new_note: label(CommandId::NewNote),
        new_bug: label(CommandId::NewBug),
        grid: label(CommandId::Grid),
        board: label(CommandId::Board),
        copy_ai: label(CommandId::CopyForAi),
        paste_ai: label(CommandId::PasteAnswer),
        sync: label(CommandId::Sync),
        settings: label(CommandId::Settings),
    });
}

impl App {
    /// The recently opened notes, newest first, for `settings.json`.
    pub fn recent(&self) -> Vec<String> {
        self.recent.clone()
    }

    /// Runs a command from the palette or a shortcut.
    fn run_command(&mut self, id: CommandId) {
        match id {
            CommandId::Palette => {
                if self.palette.is_some() {
                    self.close_palette();
                } else {
                    self.open_palette(PaletteMode::Main);
                }
                return;
            }
            CommandId::GoToProject => {
                if self.palette.is_some() {
                    self.set_palette_mode(PaletteMode::Projects);
                } else {
                    self.open_palette(PaletteMode::Projects);
                }
                return;
            }
            _ => {}
        }
        // A shortcut never comes over a dialog (the dialog has the keyboard),
        // but a command from the palette closes it first. The command runs
        // once the window has taken the keyboard back from the palette, so
        // a command that puts it in a field (Ctrl N) keeps it there.
        if self.palette.is_some() {
            self.close_palette();
            let this = self.this.clone();
            Timer::single_shot(Duration::ZERO, move || {
                with_app(&this, move |a| a.run_command(id));
            });
            return;
        }
        self.sync_external();
        match id {
            CommandId::Palette | CommandId::GoToProject => {}
            CommandId::NewNote => self.new_note(),
            CommandId::NewBug => self.new_bug(),
            CommandId::Grid => self.set_board(false),
            CommandId::Board => self.set_board(true),
            CommandId::OpenReview => self.select_scope(3, ""),
            CommandId::CopyForAi => self.open_copy_dialog(),
            CommandId::PasteAnswer => self.go_to_paste(),
            CommandId::Sync => self.sync_clicked(),
            CommandId::Archive => self.select_scope(2, ""),
            CommandId::Share => self.open_share(),
            CommandId::Settings => self.open_settings(),
        }
    }

    /// "Новый баг по шаблону": an untitled note with the "Баг" label and the
    /// bug template, opened.
    fn new_bug(&mut self) {
        // As "Новая заметка": "Архив" and "На проверку" would not list it.
        if matches!(self.scope, Scope::Archive | Scope::Review) {
            self.select_scope(0, "");
        }
        let mut note = Note::new_user(
            "",
            self.quick_project.clone(),
            vec![BUG.to_owned()],
            Timestamp::now(),
        );
        apply_bug_rules(None, &mut note);
        let id = note.id.clone();
        self.add_note(note);
        self.refresh();
        self.open_note(&id);
    }

    /// "Вставить ответ ИИ": the paste field of "На проверку". The cards go
    /// to the project that was open.
    fn go_to_paste(&mut self) {
        let project = match &self.scope {
            Scope::Project(id) => Some(id.clone()),
            _ => None,
        };
        self.paste_select_project(project.as_deref().unwrap_or(""));
        self.select_scope(3, "");
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_paste_focus_wanted(true);
        }
    }

    // ---- the palette ----

    /// A dialog is open: the palette does not go over it.
    fn modal_open(&self) -> bool {
        let Some(ui) = self.ui() else { return true };
        let s = ui.global::<AppState>();
        s.get_label_dialog_open()
            || s.get_project_dialog_open()
            || s.get_copy_dialog_open()
            || s.get_confirm_delete_all_open()
            || s.get_settings_open()
            || s.get_share_open()
    }

    fn open_palette(&mut self, mode: PaletteMode) {
        if self.modal_open() {
            return;
        }
        self.sync_external();
        self.palette = Some(Palette {
            mode,
            query: String::new(),
            targets: Vec::new(),
            index: None,
            pending: false,
        });
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_palette_text(SharedString::new());
            state.set_palette_open(true);
        }
        self.fill_palette();
    }

    pub(super) fn close_palette(&mut self) {
        self.palette_timer.stop();
        if self.palette.take().is_none() {
            return;
        }
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_palette_open(false);
            state.set_palette_rows(ModelRc::default());
        }
    }

    fn set_palette_mode(&mut self, mode: PaletteMode) {
        let Some(p) = &mut self.palette else { return };
        p.mode = mode;
        p.query.clear();
        p.pending = false;
        self.palette_timer.stop();
        if let Some(ui) = self.ui() {
            ui.global::<AppState>()
                .set_palette_text(SharedString::new());
        }
        self.fill_palette();
    }

    fn palette_edited(&mut self, text: &str) {
        let Some(p) = &mut self.palette else { return };
        p.query = text.to_owned();
        p.pending = true;
        let this = self.this.clone();
        self.palette_timer
            .start(TimerMode::SingleShot, DEBOUNCE, move || {
                with_app(&this, App::fill_palette);
            });
    }

    fn palette_key(&mut self, pressed: i32) {
        // A key right after typing acts on what was typed.
        if self.palette.as_ref().is_some_and(|p| p.pending) {
            self.palette_timer.stop();
            self.fill_palette();
        }
        let Some(p) = &self.palette else { return };
        let index = p.index.map_or(-1, |i| i as i32);
        match pressed {
            key::UP => self.move_selection(false),
            key::DOWN => self.move_selection(true),
            key::ENTER => self.palette_activate(index),
            key::TAB => self.palette_actions(index),
            key::ESCAPE => self.palette_back(),
            _ => {}
        }
    }

    /// Esc: from a nested list one step back, from the main list closed.
    fn palette_back(&mut self) {
        let Some(p) = &self.palette else { return };
        match p.mode.clone() {
            PaletteMode::Main => self.close_palette(),
            PaletteMode::Projects | PaletteMode::Actions(_) => {
                self.set_palette_mode(PaletteMode::Main)
            }
            PaletteMode::Statuses(id) | PaletteMode::Labels(id) => {
                self.set_palette_mode(PaletteMode::Actions(id))
            }
        }
    }

    fn move_selection(&mut self, down: bool) {
        let Some(p) = &mut self.palette else { return };
        let rows: Vec<usize> = (0..p.targets.len())
            .filter(|&i| p.targets[i].is_some())
            .collect();
        if rows.is_empty() {
            return;
        }
        let at = p.index.and_then(|i| rows.iter().position(|&r| r == i));
        let next = match (at, down) {
            (None, _) => 0,
            (Some(at), true) => (at + 1) % rows.len(),
            (Some(at), false) => (at + rows.len() - 1) % rows.len(),
        };
        p.index = Some(rows[next]);
        let index = rows[next] as i32;
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_palette_index(index);
        }
    }

    fn palette_target(&self, row: i32) -> Option<Target> {
        let p = self.palette.as_ref()?;
        p.targets.get(usize::try_from(row).ok()?).cloned().flatten()
    }

    /// The note the nested list is about.
    fn palette_note(&self) -> Option<String> {
        match &self.palette.as_ref()?.mode {
            PaletteMode::Actions(id) | PaletteMode::Statuses(id) | PaletteMode::Labels(id) => {
                Some(id.clone())
            }
            _ => None,
        }
    }

    /// Enter or a click on a row.
    fn palette_activate(&mut self, row: i32) {
        let Some(target) = self.palette_target(row) else {
            return;
        };
        let note = self.palette_note();
        match target {
            Target::Note(id) => {
                self.close_palette();
                self.open_found_note(&id);
            }
            Target::Command(id) => self.run_command(id),
            Target::Project(id) => {
                self.close_palette();
                self.select_scope(4, &id);
            }
            Target::Action(action) => {
                let Some(id) = note else { return };
                match action {
                    NoteAction::Open => {
                        self.close_palette();
                        self.open_found_note(&id);
                    }
                    NoteAction::Status => self.set_palette_mode(PaletteMode::Statuses(id)),
                    NoteAction::Label => self.set_palette_mode(PaletteMode::Labels(id)),
                    NoteAction::CopyAi => {
                        self.close_palette();
                        if let Some(index) = self.note_index(&id) {
                            self.copy_note_for_ai(index);
                        }
                    }
                    NoteAction::Archive => {
                        self.close_palette();
                        if let Some(index) = self.note_index(&id) {
                            let archived = !self.notes[index].archived;
                            self.edit_from_palette(&id, NoteEdit::Archived(archived));
                        }
                    }
                }
            }
            Target::Status(status) => {
                self.close_palette();
                if let Some(id) = note {
                    self.edit_from_palette(&id, NoteEdit::Status(status));
                }
            }
            Target::Label(name) => {
                self.close_palette();
                if let Some(id) = note {
                    self.edit_from_palette(&id, NoteEdit::ToggleLabel(name));
                }
            }
        }
    }

    /// Tab on a note row (or its "действия" button): the note's actions.
    fn palette_actions(&mut self, row: i32) {
        if let Some(Target::Note(id)) = self.palette_target(row) {
            self.set_palette_mode(PaletteMode::Actions(id));
        }
    }

    /// A change to a note picked in the palette; the open note goes through
    /// its screen, so the screen shows it.
    fn edit_from_palette(&mut self, id: &str, edit: NoteEdit) {
        self.sync_external();
        if self.dialog.as_deref() == Some(id) {
            self.dialog_change(edit);
        } else {
            self.change_note(id, edit);
        }
    }

    /// Opens a found note. When the current view does not list it, the
    /// view changes to one that does, so the list beside it makes sense.
    fn open_found_note(&mut self, id: &str) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        if !self.shown.contains(&index) {
            let note = &self.notes[index];
            let (kind, project) = if note.review_pending {
                (3, String::new())
            } else if note.archived {
                (2, String::new())
            } else if let Some(project) = &note.project_id {
                (4, project.clone())
            } else {
                (0, String::new())
            };
            self.filters.status = None;
            self.filters.label = None;
            self.filters.query.clear();
            self.select_scope(kind, &project);
        }
        self.open_note(id);
    }

    /// Builds the palette's rows for its mode and query.
    fn fill_palette(&mut self) {
        let Some(p) = &self.palette else { return };
        let query = p.query.trim().to_lowercase();
        let mut list = RowList::default();
        let (placeholder, scope, hint) = match p.mode.clone() {
            PaletteMode::Main => {
                self.main_rows(&query, &mut list);
                (
                    strings::PALETTE_PLACEHOLDER.to_owned(),
                    strings::PALETTE_SCOPE.to_owned(),
                    strings::PALETTE_HINT,
                )
            }
            PaletteMode::Projects => {
                self.project_rows(&query, &mut list);
                (
                    strings::PALETTE_PROJECT_PLACEHOLDER.to_owned(),
                    strings::PALETTE_PROJECT_SCOPE.to_owned(),
                    strings::PALETTE_NESTED_HINT,
                )
            }
            PaletteMode::Actions(id) => {
                self.action_rows(&id, &query, &mut list);
                (
                    strings::PALETTE_ACTION_PLACEHOLDER.to_owned(),
                    self.note_scope(&id),
                    strings::PALETTE_NESTED_HINT,
                )
            }
            PaletteMode::Statuses(id) => {
                self.status_rows(&id, &query, &mut list);
                (
                    strings::PALETTE_STATUS_PLACEHOLDER.to_owned(),
                    self.note_scope(&id),
                    strings::PALETTE_NESTED_HINT,
                )
            }
            PaletteMode::Labels(id) => {
                self.label_rows(&id, &query, &mut list);
                (
                    strings::PALETTE_LABEL_PLACEHOLDER.to_owned(),
                    self.note_scope(&id),
                    strings::PALETTE_NESTED_HINT,
                )
            }
        };
        let index = list.targets.iter().position(Option::is_some);
        let Some(p) = &mut self.palette else { return };
        p.pending = false;
        p.index = index;
        p.targets = list.targets;
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        state.set_palette_rows(ModelRc::new(VecModel::from(list.rows)));
        state.set_palette_height(list.y + LIST_PAD);
        state.set_palette_index(index.map_or(-1, |i| i as i32));
        state.set_palette_placeholder(placeholder.into());
        state.set_palette_scope(scope.into());
        state.set_palette_hint(hint.into());
        state.set_palette_token(state.get_palette_token().wrapping_add(1));
    }

    /// "RK-41 · Название" above a note's nested lists.
    fn note_scope(&self, id: &str) -> String {
        let Some(index) = self.note_index(id) else {
            return String::new();
        };
        let note = &self.notes[index];
        let number = self.numbers.get(id).map_or("", String::as_str);
        format!("{number} · {}", note_title(note))
    }

    fn main_rows(&self, query: &str, list: &mut RowList) {
        let active = active_project_ids(&self.projects);
        if query.is_empty() {
            let mut shown: Vec<usize> = self
                .recent
                .iter()
                .filter_map(|id| self.note_index(id))
                .filter(|&i| is_listed(&self.notes[i], &active))
                .collect();
            // Fewer opened notes than places: the latest changed fill in.
            if shown.len() < MAX_RECENT {
                let mut rest: Vec<usize> = (0..self.notes.len())
                    .filter(|i| !shown.contains(i) && is_listed(&self.notes[*i], &active))
                    .collect();
                rest.sort_by(|a, b| self.notes[*b].updated_at.cmp(&self.notes[*a].updated_at));
                rest.truncate(MAX_RECENT - shown.len());
                shown.extend(rest);
            }
            if !shown.is_empty() {
                list.caption(strings::palette_recent(shown.len()));
                for i in shown {
                    list.note(
                        self.note_row(i, Hit::Title(Marked::plain(note_title(&self.notes[i])))),
                    );
                }
            }
        } else {
            // A project by its name first: the rows of "Перейти к проекту…".
            self.project_rows(query, list);
            let lookup = Query::new(query);
            let mut found: Vec<(usize, Hit)> = self
                .notes
                .iter()
                .enumerate()
                .filter(|(_, n)| is_listed(n, &active))
                .filter_map(|(i, n)| {
                    palette::hit(n, &self.haystacks[i], &lookup, query).map(|h| (i, h))
                })
                .collect();
            palette::rank(&mut found, &self.notes);
            if !found.is_empty() {
                list.caption(strings::palette_found(
                    found.len().min(MAX_FOUND),
                    found.len(),
                ));
                for (i, hit) in found.into_iter().take(MAX_FOUND) {
                    list.note(self.note_row(i, hit));
                }
            }
        }

        let shareable = self.shareable_project().is_some();
        let commands: Vec<(CommandId, Marked)> = COMMANDS
            .iter()
            .filter(|c| c.listed && (c.id != CommandId::Share || shareable))
            .filter_map(|c| {
                if query.is_empty() {
                    Some((c.id, Marked::plain(c.title)))
                } else {
                    palette::mark(c.title, query).map(|m| (c.id, m))
                }
            })
            .collect();
        if !commands.is_empty() {
            list.caption(strings::PALETTE_COMMANDS.to_owned());
            for (id, title) in commands {
                let command = palette::command(id);
                list.item(
                    Target::Command(id),
                    ItemRow {
                        title,
                        meta: String::new(),
                        icon: command.icon,
                        color: -1,
                        keys: command.shortcut.map_or("", |s| s.label),
                        nested: command.nested,
                    },
                );
            }
        }
    }

    fn note_row(&self, index: usize, hit: Hit) -> (Target, PaletteRow) {
        let note = &self.notes[index];
        let mut meta = Vec::new();
        if let Some(number) = self.numbers.get(&note.id) {
            meta.push(number.clone());
        }
        let project = project_name(note, &self.projects);
        if !project.is_empty() {
            meta.push(project.to_owned());
        }
        if !note.labels.is_empty() {
            meta.push(note.labels.join(", "));
        }
        meta.push(strings::status(note.status).to_owned());
        if note.archived {
            meta.push(strings::PALETTE_ARCHIVED.to_owned());
        }
        let (title, solution) = match hit {
            Hit::Title(mut m) => {
                palette::shorten_before(&mut m, 40);
                (m, None)
            }
            Hit::Body => (Marked::plain(note_title(note)), None),
            Hit::Solution(m) => (Marked::plain(note_title(note)), Some(m)),
        };
        let solution_shown = solution.is_some();
        let solution = solution.unwrap_or_default();
        let row = PaletteRow {
            kind: KIND_NOTE,
            before: title.before.into(),
            hit: title.matched.into(),
            after: title.after.into(),
            meta: meta.join(" · ").into(),
            has_solution: solution_shown,
            solution_before: solution.before.into(),
            solution_hit: solution.matched.into(),
            solution_after: solution.after.into(),
            status: status_index(note.status),
            untitled: note.title.trim().is_empty(),
            height: if solution_shown {
                NOTE_HEIGHT + SOLUTION_HEIGHT
            } else {
                NOTE_HEIGHT
            },
            ..Default::default()
        };
        (Target::Note(note.id.clone()), row)
    }

    fn project_rows(&self, query: &str, list: &mut RowList) {
        let items: Vec<_> = self
            .sidebar_projects
            .iter()
            .filter_map(|p| filter_mark(&p.name, query).map(|m| (p, m)))
            .collect();
        if items.is_empty() {
            return;
        }
        list.caption(strings::PALETTE_PROJECTS.to_owned());
        for (project, title) in items {
            list.item(
                Target::Project(project.id.to_string()),
                ItemRow {
                    title,
                    meta: strings::palette_count(project.count as usize),
                    icon: icon::FOLDER,
                    color: project.color,
                    keys: "",
                    nested: false,
                },
            );
        }
    }

    fn action_rows(&self, id: &str, query: &str, list: &mut RowList) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        let archived = self.notes[index].archived;
        let actions = [
            (NoteAction::Open, strings::ACTION_OPEN, icon::OPEN, false),
            (
                NoteAction::Status,
                strings::ACTION_STATUS,
                icon::INBOX,
                true,
            ),
            (NoteAction::Label, strings::ACTION_LABEL, icon::TAG, true),
            (
                NoteAction::CopyAi,
                strings::ACTION_COPY_AI,
                icon::COPY,
                false,
            ),
            (
                NoteAction::Archive,
                if archived {
                    strings::ACTION_UNARCHIVE
                } else {
                    strings::ACTION_ARCHIVE
                },
                icon::ARCHIVE,
                false,
            ),
        ];
        let items: Vec<_> = actions
            .into_iter()
            .filter_map(|a| filter_mark(a.1, query).map(|m| (a, m)))
            .collect();
        if items.is_empty() {
            return;
        }
        list.caption(strings::PALETTE_ACTIONS.to_owned());
        for ((action, _, icon, nested), title) in items {
            list.item(
                Target::Action(action),
                ItemRow {
                    title,
                    meta: String::new(),
                    icon,
                    color: -1,
                    keys: "",
                    nested,
                },
            );
        }
    }

    fn status_rows(&self, id: &str, query: &str, list: &mut RowList) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        let current = self.notes[index].status;
        let items: Vec<_> = Status::ALL
            .iter()
            .copied()
            .filter_map(|s| filter_mark(strings::status(s), query).map(|m| (s, m)))
            .collect();
        if items.is_empty() {
            return;
        }
        list.caption(strings::PALETTE_STATUSES.to_owned());
        for (status, title) in items {
            list.item(
                Target::Status(status),
                ItemRow {
                    title,
                    meta: if status == current {
                        strings::PALETTE_CURRENT.to_owned()
                    } else {
                        String::new()
                    },
                    icon: -1 - status_index(status),
                    color: -1,
                    keys: "",
                    nested: false,
                },
            );
        }
    }

    fn label_rows(&self, id: &str, query: &str, list: &mut RowList) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        let note = &self.notes[index];
        let items: Vec<_> = self
            .labels
            .iter()
            .filter_map(|l| filter_mark(&l.name, query).map(|m| (l, m)))
            .collect();
        if items.is_empty() {
            return;
        }
        list.caption(strings::PALETTE_LABELS.to_owned());
        for (label, title) in items {
            let has = has_label(&note.labels, &label.name);
            list.item(
                Target::Label(label.name.clone()),
                ItemRow {
                    title,
                    meta: if has {
                        strings::PALETTE_LABEL_SET.to_owned()
                    } else {
                        String::new()
                    },
                    icon: icon::TAG,
                    color: label_color_index(label.color),
                    keys: "",
                    nested: false,
                },
            );
        }
    }
}

/// The whole text when there is no query, else the text with the match
/// marked, or `None` when it does not match.
fn filter_mark(text: &str, query: &str) -> Option<Marked> {
    if query.is_empty() {
        Some(Marked::plain(text))
    } else {
        palette::mark(text, query)
    }
}

/// A plain row: a command, a project, an action, a status or a label.
struct ItemRow {
    title: Marked,
    meta: String,
    /// An index of `palette::icon`; negative: a status dot (-1 - status).
    icon: i32,
    /// A colored square instead of the icon's gray (projects, labels).
    color: i32,
    keys: &'static str,
    nested: bool,
}

/// The rows being built, placed one under another.
struct RowList {
    rows: Vec<PaletteRow>,
    targets: Vec<Option<Target>>,
    y: f32,
}

impl Default for RowList {
    fn default() -> Self {
        RowList {
            rows: Vec::new(),
            targets: Vec::new(),
            y: LIST_PAD,
        }
    }
}

impl RowList {
    fn push(&mut self, target: Option<Target>, mut row: PaletteRow) {
        row.y = self.y;
        self.y += row.height;
        self.rows.push(row);
        self.targets.push(target);
    }

    fn caption(&mut self, text: String) {
        self.push(
            None,
            PaletteRow {
                kind: KIND_CAPTION,
                before: text.into(),
                height: CAPTION_HEIGHT,
                ..Default::default()
            },
        );
    }

    fn note(&mut self, (target, row): (Target, PaletteRow)) {
        self.push(Some(target), row);
    }

    fn item(&mut self, target: Target, item: ItemRow) {
        self.push(
            Some(target),
            PaletteRow {
                kind: KIND_ITEM,
                before: item.title.before.into(),
                hit: item.title.matched.into(),
                after: item.title.after.into(),
                meta: item.meta.into(),
                icon: item.icon,
                color: item.color,
                keys: item.keys.into(),
                nested: item.nested,
                height: ITEM_HEIGHT,
                ..Default::default()
            },
        );
    }
}
