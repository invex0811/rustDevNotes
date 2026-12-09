//! The window's logic: keeps the notes in memory, answers the interface's
//! callbacks, saves every change to SQLite and feeds the grid only the cards
//! that are on screen.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use devnotes_core::ai_import::{AI_INSTRUCTION, AiImport, AiImportError, parse_ai_import};
use devnotes_core::ai_text::{AiTextItem, build_ai_text};
use devnotes_core::bugs::{apply_bug_rules, shows_solution};
use devnotes_core::checklist::{BodyLine, parse_body};
use devnotes_core::labels::{
    Label, all_labels, find_label, has_label, is_same_label, label_color, remove_label,
    rename_label, validate_label_name,
};
use devnotes_core::project::{
    active_projects, is_shared, new_local_project, validate_project_name,
};
use devnotes_core::quick_input::parse_quick_input;
use devnotes_core::selectors::{
    Filters, Query, Scope, active_project_ids, count_notes, is_listed, search_text, select_notes,
};
use devnotes_core::timestamp::note_day;
use devnotes_core::{
    CustomLabel, LabelColor, Note, NoteColor, NoteEdit, Project, Source, Status, Timestamp,
};
use devnotes_sheets::{Credentials, Engine, SyncState};
use devnotes_store::Store;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use time::{Date, UtcOffset};

mod about;
mod commands;
mod share;
mod sync;

use crate::grid::{self, BadgeKind, CardContent, CardInput, CardStyle, Placement, PreviewLine};
use crate::strings;
use crate::text::{FontKind, TextMeasure};
use crate::{
    AppState, AppWindow, BadgeData, BoardColumnData, CardData, ChecklistItem, ChipItem, CopyItem,
    DialogLabel, LabelItem, NoteListItem, PasteItem, PreviewLineData, ProjectItem,
};

/// Text edits in the note dialog are written after this pause in typing.
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// How long "Удалено" with "Отменить" stays on screen.
const UNDO_TIME: Duration = Duration::from_secs(5);
/// Cards are prepared this far above and below the visible area.
const OVERSCAN: f32 = 600.0;
/// How often the window looks for changes made by the other process
/// (`devnotes.exe mcp`): while the window is visible, and while minimized.
const WATCH_VISIBLE: Duration = Duration::from_secs(2);
const WATCH_MINIMIZED: Duration = Duration::from_secs(15);
/// The watch timer ticks this often and checks when a check is due.
const WATCH_TICK: Duration = Duration::from_secs(1);
/// Ticks may come a little early; a check this close to due is not skipped.
const WATCH_SLACK: Duration = Duration::from_millis(100);
/// How long closing the window waits for queued changes to reach Google.
const SHUTDOWN_FLUSH: Duration = Duration::from_secs(5);

/// What a measured card depends on besides the note's id.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CardKey {
    updated_at: Timestamp,
    width: f32,
    style: CardStyle,
    epoch: u64,
}

struct CachedCard {
    key: CardKey,
    /// Unique per measured content, so a slot can tell it is up to date.
    generation: u64,
    content: CardContent,
}

/// What a slot of the card pool currently shows.
#[derive(Debug, Clone, PartialEq)]
struct SlotKey {
    id: String,
    generation: u64,
    x: f32,
    y: f32,
    selected: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Viewport {
    width: f32,
    height: f32,
    /// Scroll offset from the top of the grid (negative above it).
    top: f32,
}

#[derive(Default)]
struct GridLayout {
    column_width: f32,
    heights: Vec<f32>,
    placements: Vec<Placement>,
}

enum LabelDialog {
    New,
    Edit(String),
}

enum ProjectDialog {
    New,
    Edit(String),
}

pub struct App {
    ui: slint::Weak<AppWindow>,
    this: Weak<RefCell<App>>,
    store: Store,
    offset: UtcOffset,

    notes: Vec<Note>,
    /// Lowercased search text, parallel to `notes`.
    haystacks: Vec<String>,
    by_id: HashMap<String, usize>,
    /// "RK-41" for every note, recounted on each refresh.
    numbers: HashMap<String, String>,
    custom_labels: Vec<CustomLabel>,
    labels: Vec<Label>,
    projects: Vec<Project>,

    scope: Scope,
    filters: Filters,
    quick_project: Option<String>,
    /// "Доска" is chosen in the header switch (the review scope has its
    /// own cards either way).
    board: bool,
    /// Selected notes in the order they were picked.
    selected: Vec<String>,

    measure: TextMeasure,
    /// Indices into `notes` in display order.
    shown: Vec<usize>,
    cards: HashMap<String, CachedCard>,
    generation: u64,
    /// Bumped when something every card shows changes: label colors,
    /// project names, the current day.
    epoch: u64,
    today: Date,
    grid: GridLayout,
    viewport: Viewport,
    slots: Rc<VecModel<CardData>>,
    slot_keys: Vec<Option<SlotKey>>,
    board_columns: Vec<BoardColumnData>,

    sidebar_projects: Vec<ProjectItem>,
    sidebar_labels: Vec<LabelItem>,
    quick_chips: Vec<ChipItem>,

    dialog: Option<String>,
    dialog_projects: Vec<Option<String>>,
    dialog_dirty: bool,
    /// The dialog note as last saved, while it has unsaved typing: tells
    /// which text fields the user changed when the other process writes.
    dialog_base: Option<Note>,
    save_timer: Timer,
    toast_timer: Timer,
    /// Notes the toast's "Отменить" brings back.
    undo_notes: Vec<String>,
    label_dialog: Option<LabelDialog>,
    project_dialog: Option<ProjectDialog>,

    /// "Скопировать для ИИ": the notes offered and whether each is checked.
    copy_notes: Vec<(String, bool)>,
    copy_items: Rc<VecModel<CopyItem>>,
    copy_text: String,
    /// "Вставить от ИИ": the last reading of the answer.
    paste: Option<Result<AiImport, AiImportError>>,
    paste_project: Option<String>,

    /// `PRAGMA data_version` when the window last looked; it changes when
    /// the other process commits.
    data_version: i64,
    last_check: Instant,
    watch_timer: Timer,

    /// The program's data folder: `local.db` and the sheets' databases.
    data_dir: PathBuf,
    /// The connected spreadsheet; `None` means only on this computer.
    credentials: Option<Credentials>,
    engine: Option<Engine>,
    sync_state: SyncState,
    /// The last error the sync reported, for the settings dialog.
    sync_error: String,
    /// When the sync last finished, for "Синхронизировано · 2 мин".
    synced_at: Option<Instant>,
    /// The minutes the sync card shows now.
    sync_age_shown: Option<u64>,
    /// When the window last asked for a pull on getting focus.
    last_focus_pull: Option<Instant>,
    /// The key made for a spreadsheet not connected yet. It stays until
    /// the program closes, so copying the script twice gives one key.
    new_key: Option<String>,
    /// How often the sync reads the spreadsheet on its own (shared projects).
    poll_every: Option<Duration>,

    /// The command palette, while it is open.
    palette: Option<commands::Palette>,
    palette_timer: Timer,
    /// The notes opened last, newest first (kept in `settings.json`).
    recent: Vec<String>,
}

impl App {
    /// Loads the data, connects every callback and fills the window.
    pub fn start(
        ui: &AppWindow,
        store: Store,
        data_dir: PathBuf,
        credentials: Option<Credentials>,
        board: bool,
        recent: Vec<String>,
    ) -> anyhow::Result<Rc<RefCell<App>>> {
        let notes = store.load_notes()?;
        let custom_labels = store.load_labels()?;
        let projects = store.load_projects()?;
        let data_version = store.data_version()?;
        let offset = UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC);
        tracing::info!(
            notes = notes.len(),
            labels = custom_labels.len(),
            projects = projects.len(),
            "data loaded"
        );

        let haystacks = notes.iter().map(search_text).collect();
        let by_id = notes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let labels = all_labels(&custom_labels);
        let slots = Rc::new(VecModel::<CardData>::default());
        ui.global::<AppState>()
            .set_cards(ModelRc::from(slots.clone()));
        let copy_items = Rc::new(VecModel::<CopyItem>::default());
        ui.global::<AppState>()
            .set_copy_items(ModelRc::from(copy_items.clone()));

        let app = App {
            ui: ui.as_weak(),
            this: Weak::new(),
            store,
            offset,
            notes,
            haystacks,
            by_id,
            numbers: HashMap::new(),
            custom_labels,
            labels,
            projects,
            scope: Scope::All,
            filters: Filters::default(),
            quick_project: None,
            board,
            selected: Vec::new(),
            measure: TextMeasure::new(),
            shown: Vec::new(),
            cards: HashMap::new(),
            generation: 0,
            epoch: 0,
            today: local_date(offset),
            grid: GridLayout::default(),
            viewport: Viewport::default(),
            slots,
            slot_keys: Vec::new(),
            board_columns: Vec::new(),
            sidebar_projects: Vec::new(),
            sidebar_labels: Vec::new(),
            quick_chips: Vec::new(),
            dialog: None,
            dialog_projects: Vec::new(),
            dialog_dirty: false,
            dialog_base: None,
            save_timer: Timer::default(),
            toast_timer: Timer::default(),
            undo_notes: Vec::new(),
            label_dialog: None,
            project_dialog: None,
            copy_notes: Vec::new(),
            copy_items,
            copy_text: String::new(),
            paste: None,
            paste_project: None,
            data_version,
            last_check: Instant::now(),
            watch_timer: Timer::default(),
            data_dir,
            credentials,
            engine: None,
            sync_state: SyncState::Synced,
            sync_error: String::new(),
            synced_at: None,
            sync_age_shown: None,
            last_focus_pull: None,
            new_key: None,
            poll_every: None,
            palette: None,
            palette_timer: Timer::default(),
            recent,
        };
        let app = Rc::new_cyclic(|this| {
            let mut app = app;
            app.this = this.clone();
            RefCell::new(app)
        });
        connect(ui, &app);
        sync::install(ui, &app);
        share::install(ui, &app);
        about::install(ui, &app);
        commands::install(ui, &app);
        {
            let mut a = app.borrow_mut();
            a.set_quick_hint(None);
            a.refresh();
            a.start_sync();
            let weak = Rc::downgrade(&app);
            a.watch_timer
                .start(TimerMode::Repeated, WATCH_TICK, move || {
                    with_app(&weak, App::watch_tick);
                });
        }
        Ok(app)
    }

    /// Writes whatever is still waiting; called when the window closes.
    pub fn shutdown(&mut self) {
        self.flush_dialog(false);
        self.stop_sync(SHUTDOWN_FLUSH);
    }

    fn ui(&self) -> Option<AppWindow> {
        self.ui.upgrade()
    }

    // ---- notes ----

    fn note_index(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// Applies a change in memory. The card is measured again next time.
    fn edit_note(&mut self, index: usize, edit: NoteEdit) -> bool {
        let changed = self.notes[index].apply(edit, Timestamp::now());
        if changed {
            let note = &self.notes[index];
            self.cards.remove(&note.id);
            self.haystacks[index] = search_text(note);
        }
        changed
    }

    fn persist(&self, index: usize) {
        let note = &self.notes[index];
        if let Err(err) = self.store.save_note(note) {
            tracing::error!(id = %note.id, "failed to save note: {err}");
        }
        self.nudge_sync();
    }

    /// Edit, save and redraw in one go.
    fn change_note(&mut self, id: &str, edit: NoteEdit) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        if self.edit_note(index, edit) {
            self.persist(index);
            self.refresh();
        }
    }

    fn add_note(&mut self, note: Note) {
        let index = self.notes.len();
        self.haystacks.push(search_text(&note));
        self.by_id.insert(note.id.clone(), index);
        self.notes.push(note);
        self.persist(index);
    }

    // ---- changes from the other process ----

    fn watch_tick(&mut self) {
        let minimized = self.ui().is_some_and(|ui| ui.window().is_minimized());
        let every = if minimized {
            WATCH_MINIMIZED
        } else {
            WATCH_VISIBLE
        };
        if self.last_check.elapsed() + WATCH_SLACK >= every {
            self.sync_external();
        }
        self.update_poll();
        self.tick_sync_age();
    }

    /// Picks up what `devnotes.exe mcp` (or another copy of the program)
    /// wrote to the database. Also runs before every change the user makes,
    /// so the window never saves over a newer note.
    fn sync_external(&mut self) {
        self.last_check = Instant::now();
        let version = match self.store.data_version() {
            Ok(version) => version,
            Err(err) => {
                tracing::error!("failed to check the database for changes: {err}");
                return;
            }
        };
        if version == self.data_version {
            return;
        }
        self.data_version = version;
        if let Err(err) = self.reload_external() {
            tracing::error!("failed to load changes from another process: {err}");
        }
        // `devnotes.exe mcp` queues its changes too.
        self.nudge_sync();
    }

    /// Loads everything again and updates in place, so indices into `notes`
    /// stay valid. Notes the other process cannot remove stay as they are.
    fn reload_external(&mut self) -> devnotes_store::Result<()> {
        let fresh = self.store.load_notes()?;
        let custom_labels = self.store.load_labels()?;
        let mut projects = self.store.load_projects()?;

        // Only the sync removes rows (a note deleted by hand in the sheet).
        let removed = {
            let ids: HashSet<&str> = fresh.iter().map(|n| n.id.as_str()).collect();
            let before = self.notes.len();
            if self.notes.iter().any(|n| !ids.contains(n.id.as_str())) {
                let keep: Vec<bool> = self
                    .notes
                    .iter()
                    .map(|n| ids.contains(n.id.as_str()))
                    .collect();
                let mut flags = keep.iter();
                self.notes.retain(|_| *flags.next().unwrap_or(&true));
                let mut flags = keep.iter();
                self.haystacks.retain(|_| *flags.next().unwrap_or(&true));
                self.by_id = self
                    .notes
                    .iter()
                    .enumerate()
                    .map(|(i, n)| (n.id.clone(), i))
                    .collect();
                self.cards.retain(|id, _| ids.contains(id.as_str()));
                self.undo_notes.retain(|id| ids.contains(id.as_str()));
                if self.dialog.as_deref().is_some_and(|id| !ids.contains(id)) {
                    self.close_dialog();
                }
            }
            before - self.notes.len()
        };

        let (mut added, mut changed) = (0, 0);
        for mut note in fresh {
            let Some(index) = self.note_index(&note.id) else {
                let index = self.notes.len();
                self.haystacks.push(search_text(&note));
                self.by_id.insert(note.id.clone(), index);
                self.notes.push(note);
                added += 1;
                continue;
            };
            if self.dialog_dirty && self.dialog.as_deref() == Some(note.id.as_str()) {
                let merged =
                    merge_dialog_edits(&note, &self.notes[index], self.dialog_base.as_ref());
                self.dialog_base = Some(note);
                note = merged;
            }
            if note != self.notes[index] {
                self.cards.remove(&note.id);
                self.haystacks[index] = search_text(&note);
                self.notes[index] = note;
                changed += 1;
            }
        }

        let labels = all_labels(&custom_labels);
        let labels_changed = labels != self.labels;
        self.custom_labels = custom_labels;
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        let mut known = self.projects.clone();
        known.sort_by(|a, b| a.id.cmp(&b.id));
        let projects_changed = projects != known;
        if added == 0 && changed == 0 && removed == 0 && !labels_changed && !projects_changed {
            return Ok(());
        }
        tracing::info!(
            added,
            changed,
            removed,
            labels_changed,
            projects_changed,
            "picked up changes from another process"
        );
        if labels_changed {
            self.labels = labels;
        }
        if projects_changed {
            self.projects = projects;
        }
        if labels_changed || projects_changed {
            self.epoch += 1;
        }

        let active = active_project_ids(&self.projects);
        self.selected.retain(|id| {
            self.by_id
                .get(id)
                .is_some_and(|&i| is_listed(&self.notes[i], &active))
        });
        self.sync_selection_count();

        if let Some(index) = self.dialog_index() {
            let active = active_project_ids(&self.projects);
            if is_listed(&self.notes[index], &active) {
                self.refresh_dialog_texts(index);
                self.fill_dialog(false);
            } else {
                self.close_dialog();
            }
        }
        self.refresh();
        Ok(())
    }

    /// Puts changed title, text and solution into the open dialog, leaving
    /// fields that already show the right text alone (no cursor jumps).
    fn refresh_dialog_texts(&self, index: usize) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let note = &self.notes[index];
        if state.get_dialog_title() != note.title.as_str() {
            state.set_dialog_title(note.title.as_str().into());
        }
        if state.get_dialog_body() != note.body.as_str() {
            state.set_dialog_body(note.body.as_str().into());
        }
        if state.get_dialog_solution() != note.solution.as_str() {
            state.set_dialog_solution(note.solution.as_str().into());
        }
    }

    // ---- view: selection, layout, visible cards, sidebar ----

    fn refresh(&mut self) {
        self.numbers = note_numbers(&self.notes, &self.projects);
        self.select();
        self.relayout();
        self.sync_sidebar();
        self.fill_note_list();
    }

    fn select(&mut self) {
        let query = Query::new(&self.filters.query);
        let haystacks = &self.haystacks;
        self.shown = select_notes(
            &self.notes,
            &self.projects,
            &self.scope,
            &self.filters,
            |i, _| query.matches_lowered(&haystacks[i]),
        );
    }

    fn relayout(&mut self) {
        let today = local_date(self.offset);
        if today != self.today {
            self.today = today;
            self.epoch += 1;
        }
        let width = self.viewport.width;
        let style = self.style();
        let mut columns = Vec::new();
        if width >= 1.0 {
            let (placements, heights, column_width, total) = match style {
                CardStyle::Board => {
                    let (_, card_width) = grid::board_widths(width);
                    // Columns by status; inside a column the usual order.
                    let mut groups: [Vec<usize>; 3] = Default::default();
                    for &i in &self.shown {
                        groups[status_index(self.notes[i].status) as usize].push(i);
                    }
                    let mut group_heights: [Vec<f32>; 3] = Default::default();
                    for (group, heights) in groups.iter().zip(&mut group_heights) {
                        *heights = group
                            .iter()
                            .map(|&i| self.card(i, card_width, style).content.height)
                            .collect();
                    }
                    let (placements, board, total) = grid::board(
                        [&group_heights[0], &group_heights[1], &group_heights[2]],
                        width,
                    );
                    columns = board
                        .iter()
                        .zip(Status::ALL)
                        .map(|(c, status)| BoardColumnData {
                            x: c.x,
                            width: c.width,
                            height: c.height,
                            height_with_drop: c.height_with_drop,
                            drop_y: c.drop_y,
                            count: c.count as i32,
                            title: strings::status(*status).into(),
                        })
                        .collect();
                    self.shown = groups.concat();
                    (placements, group_heights.concat(), card_width, total)
                }
                CardStyle::Grid | CardStyle::Review => {
                    let (count, column_width) = if style == CardStyle::Review {
                        grid::review_columns(width)
                    } else {
                        grid::columns(width)
                    };
                    let shown = std::mem::take(&mut self.shown);
                    let heights: Vec<f32> = shown
                        .iter()
                        .map(|&i| self.card(i, column_width, style).content.height)
                        .collect();
                    self.shown = shown;
                    let (placements, total) = grid::masonry(&heights, count, column_width);
                    (placements, heights, column_width, total)
                }
            };
            self.grid = GridLayout {
                column_width,
                heights,
                placements,
            };
            if let Some(ui) = self.ui() {
                ui.global::<AppState>().set_grid_height(total);
            }
        } else {
            self.grid = GridLayout::default();
        }
        if columns != self.board_columns {
            if let Some(ui) = self.ui() {
                ui.global::<AppState>()
                    .set_board_columns(ModelRc::new(VecModel::from(columns.clone())));
            }
            self.board_columns = columns;
        }
        self.sync_empty_state();
        self.sync_slots();
    }

    /// Which cards the current view shows.
    fn style(&self) -> CardStyle {
        if self.scope == Scope::Review {
            CardStyle::Review
        } else if self.board {
            CardStyle::Board
        } else {
            CardStyle::Grid
        }
    }

    /// The measured card for `notes[index]` at `width`, from the cache when
    /// nothing it depends on has changed.
    fn card(&mut self, index: usize, width: f32, style: CardStyle) -> &CachedCard {
        let note = &self.notes[index];
        let key = CardKey {
            updated_at: note.updated_at,
            width,
            style,
            epoch: self.epoch,
        };
        let number = self.numbers.get(&note.id).map_or("", String::as_str);
        // A note moved to another project renumbers the rest of both.
        let fresh = self
            .cards
            .get(&note.id)
            .is_some_and(|c| c.key == key && c.content.number == number);
        if !fresh {
            let content = grid::measure_card(
                &self.measure,
                &CardInput {
                    note,
                    labels: &self.labels,
                    style,
                    untitled_text: strings::UNTITLED,
                    number: number.to_owned(),
                    time: strings::card_time(note.updated_at, Timestamp::now(), self.offset),
                    ai_mark: strings::ai_mark(note.source),
                },
                width,
            );
            self.generation += 1;
            self.cards.insert(
                note.id.clone(),
                CachedCard {
                    key,
                    generation: self.generation,
                    content,
                },
            );
        }
        &self.cards[&self.notes[index].id]
    }

    fn sync_empty_state(&self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        // The board shows its empty columns instead.
        let empty = self.shown.is_empty() && self.style() != CardStyle::Board;
        state.set_grid_empty(empty);
        if !empty {
            return;
        }
        let filtered = !Query::new(&self.filters.query).is_empty()
            || self.filters.status.is_some()
            || self.filters.label.is_some();
        let (title, hint) = if filtered {
            (strings::NOTHING_FOUND, strings::NOTHING_FOUND_HINT)
        } else {
            match self.scope {
                Scope::Archive => (strings::EMPTY_ARCHIVE, ""),
                Scope::Review => (strings::EMPTY_REVIEW, strings::EMPTY_REVIEW_HINT),
                _ => (strings::EMPTY_TITLE, strings::EMPTY_HINT),
            }
        };
        state.set_empty_title(title.into());
        state.set_empty_hint(hint.into());
    }

    /// Puts the cards near the visible area into the slot pool. Slots that
    /// still show the same card are left alone; the model is never rebuilt.
    fn sync_slots(&mut self) {
        let vp = self.viewport;
        let visible = if self.grid.placements.is_empty() {
            Vec::new()
        } else {
            grid::visible(
                &self.grid.placements,
                &self.grid.heights,
                vp.top - OVERSCAN,
                vp.top + vp.height + OVERSCAN,
            )
        };

        let mut wanted: Vec<(usize, SlotKey)> = Vec::with_capacity(visible.len());
        for position in visible {
            let index = self.shown[position];
            let id = &self.notes[index].id;
            let Some(cached) = self.cards.get(id) else {
                continue;
            };
            let p = self.grid.placements[position];
            wanted.push((
                position,
                SlotKey {
                    id: id.clone(),
                    generation: cached.generation,
                    x: p.x,
                    y: p.y,
                    selected: self.selected.contains(id),
                },
            ));
        }

        let mut by_id: HashMap<&str, usize> = HashMap::new();
        for (slot, key) in self.slot_keys.iter().enumerate() {
            if let Some(key) = key {
                by_id.insert(key.id.as_str(), slot);
            }
        }
        let mut taken = vec![false; self.slot_keys.len()];
        let mut assign: Vec<(Option<usize>, usize)> = Vec::with_capacity(wanted.len());
        for (n, (_, key)) in wanted.iter().enumerate() {
            match by_id.get(key.id.as_str()) {
                Some(&slot) => {
                    taken[slot] = true;
                    assign.push((Some(slot), n));
                }
                None => assign.push((None, n)),
            }
        }
        drop(by_id);
        let mut free = (0..self.slot_keys.len())
            .filter(|&s| !taken[s])
            .collect::<Vec<_>>();
        free.reverse();

        for (slot, n) in assign {
            let (position, key) = &wanted[n];
            let slot = match slot {
                Some(slot) => {
                    if self.slot_keys[slot].as_ref() == Some(key) {
                        continue;
                    }
                    slot
                }
                None => match free.pop() {
                    Some(slot) => slot,
                    None => {
                        self.slots.push(CardData::default());
                        self.slot_keys.push(None);
                        self.slot_keys.len() - 1
                    }
                },
            };
            let data = self.card_data(*position);
            self.slots.set_row_data(slot, data);
            self.slot_keys[slot] = Some(key.clone());
        }

        for slot in free {
            if self.slot_keys[slot].take().is_some() {
                self.slots.set_row_data(slot, CardData::default());
            }
        }
        while self.slot_keys.len() > wanted.len() && matches!(self.slot_keys.last(), Some(None)) {
            self.slot_keys.pop();
            self.slots.remove(self.slots.row_count() - 1);
        }
    }

    fn card_data(&self, position: usize) -> CardData {
        let note = &self.notes[self.shown[position]];
        let content = &self.cards[&note.id].content;
        let p = self.grid.placements[position];
        let tops = content.body_line_tops();
        let body: Vec<PreviewLineData> = content
            .body
            .iter()
            .zip(tops)
            .map(|(line, y)| match line {
                PreviewLine::Text(text) => PreviewLineData {
                    text: text.as_str().into(),
                    y,
                    ..Default::default()
                },
                PreviewLine::Item {
                    text,
                    checked,
                    line,
                } => PreviewLineData {
                    text: text.as_str().into(),
                    item: true,
                    checked: *checked,
                    line: *line as i32,
                    y,
                    text_width: self.measure.width(FontKind::Text, grid::BODY_SIZE, text),
                },
            })
            .collect();
        let badges: Vec<BadgeData> = content
            .badges
            .iter()
            .map(|b| BadgeData {
                text: b.text.as_str().into(),
                x: b.x,
                y: b.y,
                width: b.width,
                ai: b.kind == BadgeKind::Ai,
                color: match b.kind {
                    BadgeKind::Label(c) => label_color_index(c),
                    BadgeKind::Ai => 0,
                },
            })
            .collect();
        CardData {
            id: note.id.as_str().into(),
            shown: true,
            style: match self.style() {
                CardStyle::Grid => 0,
                CardStyle::Board => 1,
                CardStyle::Review => 2,
            },
            status: status_index(note.status),
            selected: self.selected.contains(&note.id),
            x: p.x,
            y: p.y,
            width: self.grid.column_width,
            height: content.height,
            color: note_color_index(note.color),
            pinned: note.pinned,
            number: content.number.as_str().into(),
            time: content.time.as_str().into(),
            meta_mark: content.meta_mark.as_str().into(),
            project: project_name(note, &self.projects).into(),
            status_text: strings::status(note.status).into(),
            title_y: content.title_y,
            title_lines: string_model(&content.title_lines),
            title_placeholder: content.title_placeholder,
            title_text: if content.title_placeholder {
                strings::UNTITLED.into()
            } else {
                note.title.as_str().into()
            },
            body_lines: ModelRc::new(VecModel::from(body)),
            badges: ModelRc::new(VecModel::from(badges)),
            badges_y: content.badges_y,
            progress_done: content.progress.0 as i32,
            progress_total: content.progress.1 as i32,
            progress_y: content.progress_y,
            solution_lines: string_model(&content.solution_lines),
            solution_y: content.solution_y,
            solution_height: content.solution_height,
            buttons_y: content.buttons_y,
        }
    }

    fn sync_sidebar(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let counts = count_notes(&self.notes, &self.projects, &self.scope);

        let (kind, project_id, title) = match &self.scope {
            Scope::All => (0, "", strings::ALL_NOTES.to_owned()),
            Scope::Inbox => (1, "", strings::INBOX.to_owned()),
            Scope::Archive => (2, "", strings::ARCHIVE.to_owned()),
            Scope::Review => (3, "", strings::REVIEW.to_owned()),
            Scope::NoProject => (5, "", strings::NO_PROJECT.to_owned()),
            Scope::Project(id) => (
                4,
                id.as_str(),
                self.projects
                    .iter()
                    .find(|p| &p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default(),
            ),
        };
        state.set_scope_kind(kind);
        state.set_view_mode(match self.style() {
            CardStyle::Grid => 0,
            CardStyle::Board => 1,
            CardStyle::Review => 2,
        });
        state.set_board_switch(i32::from(self.board));
        state.set_scope_project_id(project_id.into());
        state.set_scope_title(title.into());
        state.set_count_all(counts.all as i32);
        state.set_count_inbox(counts.inbox as i32);
        state.set_count_archive(counts.archive as i32);
        state.set_count_review(counts.review as i32);
        state.set_count_no_project(counts.no_project as i32);
        state.set_status_counts(ModelRc::new(VecModel::from(
            counts
                .statuses
                .iter()
                .map(|&c| c as i32)
                .collect::<Vec<_>>(),
        )));
        let project = match &self.scope {
            Scope::Project(id) => self.projects.iter().find(|p| &p.id == id),
            _ => None,
        };
        state.set_screen_caption(
            strings::screen_caption(
                kind,
                &project.map(|p| project_prefix(&p.name)).unwrap_or_default(),
                project.is_some_and(is_shared),
            )
            .into(),
        );
        state.set_screen_summary(strings::screen_summary(counts.statuses).into());
        self.sync_review_texts();
        state.set_filter_status(self.filters.status.map_or(-1, status_index));
        state.set_filter_label(self.filters.label.clone().unwrap_or_default().into());

        let unavailable = if self.credentials.is_some() {
            devnotes_sheets::sync::unavailable_projects(&self.store)
        } else {
            Vec::new()
        };
        state.set_can_share(self.shareable_project().is_some());
        let active = active_projects(&self.projects);
        let projects: Vec<ProjectItem> = active
            .iter()
            .enumerate()
            .map(|(place, p)| ProjectItem {
                id: p.id.as_str().into(),
                name: p.name.as_str().into(),
                count: counts.project(&p.id) as i32,
                shared: is_shared(p),
                unavailable: unavailable.contains(&p.id),
                initial: initial(&p.name).into(),
                color: project_color(place),
            })
            .collect();
        if projects != self.sidebar_projects {
            state.set_projects(ModelRc::new(VecModel::from(projects.clone())));
            self.sidebar_projects = projects;
        }

        let labels: Vec<LabelItem> = self
            .labels
            .iter()
            .map(|l| LabelItem {
                name: l.name.as_str().into(),
                color: label_color_index(l.color),
                count: counts.label(&l.name) as i32,
                builtin: l.builtin,
            })
            .collect();
        if labels != self.sidebar_labels {
            state.set_labels(ModelRc::new(VecModel::from(labels.clone())));
            self.sidebar_labels = labels;
        }

        let chips: Vec<ChipItem> = std::iter::once(ChipItem {
            id: SharedString::new(),
            name: strings::NO_PROJECT.into(),
        })
        .chain(active.iter().map(|p| ChipItem {
            id: p.id.as_str().into(),
            name: p.name.as_str().into(),
        }))
        .collect();
        if chips != self.quick_chips {
            state.set_quick_projects(ModelRc::new(VecModel::from(chips.clone())));
            self.quick_chips = chips;
        }
        if self
            .quick_project
            .as_ref()
            .is_some_and(|id| !active.iter().any(|p| &p.id == id))
        {
            self.quick_project = None;
        }
        state.set_quick_project_id(self.quick_project.clone().unwrap_or_default().into());
    }

    /// The review strip above the grid, the summary of "На проверку" and
    /// when Claude Code last sent a card.
    fn sync_review_texts(&self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let active = active_project_ids(&self.projects);
        let (mut mcp, mut paste) = (0, 0);
        for note in self
            .notes
            .iter()
            .filter(|n| n.review_pending && is_listed(n, &active))
        {
            if note.source == Source::AiMcp {
                mcp += 1;
            } else {
                paste += 1;
            }
        }
        let strip = if mcp + paste == 0 || self.scope == Scope::Review {
            String::new()
        } else {
            strings::review_strip(mcp + paste, paste == 0)
        };
        state.set_review_strip(strip.into());
        state.set_review_summary(strings::review_summary(mcp, paste).into());
        let last = self
            .notes
            .iter()
            .filter(|n| n.source == Source::AiMcp)
            .map(|n| n.created_at)
            .max();
        let now = Timestamp::now();
        state.set_mcp_last_call(strings::mcp_last_call(last, now, self.offset).into());
        state.set_mcp_active(last.is_some_and(|at| {
            note_day(at, now, self.offset) == devnotes_core::timestamp::NoteDay::Today
        }));
    }

    fn scroll_to_top(&self) {
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_scroll_token(state.get_scroll_token().wrapping_add(1));
        }
    }

    // ---- callbacks: sidebar, search, grid ----

    fn select_scope(&mut self, kind: i32, project_id: &str) {
        // Another area of the sidebar leaves the open note.
        self.leave_note();
        self.scope = match kind {
            1 => Scope::Inbox,
            2 => Scope::Archive,
            3 => Scope::Review,
            4 => Scope::Project(project_id.to_owned()),
            5 => Scope::NoProject,
            _ => Scope::All,
        };
        // "В проект" follows the open project.
        self.quick_project = match &self.scope {
            Scope::Project(id) => Some(id.clone()),
            _ => None,
        };
        // Selected notes of another area are out of sight; acting on them
        // from the bar would surprise.
        self.selected.clear();
        self.sync_selection_count();
        self.refresh();
        self.scroll_to_top();
    }

    fn toggle_status_filter(&mut self, index: i32) {
        let status = usize::try_from(index)
            .ok()
            .and_then(|i| Status::ALL.get(i).copied());
        self.filters.status = if self.filters.status == status {
            None
        } else {
            status
        };
        self.refresh();
        self.scroll_to_top();
    }

    fn toggle_label_filter(&mut self, name: &str) {
        let same = self
            .filters
            .label
            .as_deref()
            .is_some_and(|l| is_same_label(l, name));
        self.filters.label = if same { None } else { Some(name.to_owned()) };
        self.refresh();
        self.scroll_to_top();
    }

    fn search(&mut self, text: &str) {
        if self.filters.query == text {
            return;
        }
        self.filters.query = text.to_owned();
        self.select();
        self.relayout();
        self.scroll_to_top();
    }

    fn grid_viewport(&mut self, width: f32, height: f32, top: f32) {
        let next = Viewport { width, height, top };
        if next == self.viewport {
            return;
        }
        let resized = (next.width - self.viewport.width).abs() >= 0.5;
        self.viewport = next;
        if resized {
            self.relayout();
        } else {
            self.sync_slots();
        }
    }

    // ---- quick input ----

    /// "+ Новая" and Ctrl+N: the grid's quick input, switching to the grid
    /// first. From "Архив" and "На проверку" it goes to all notes.
    fn new_note(&mut self) {
        self.leave_note();
        if matches!(self.scope, Scope::Archive | Scope::Review) {
            self.select_scope(0, "");
        }
        if self.board {
            self.set_board(false);
        }
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_quick_focus_token(state.get_quick_focus_token().wrapping_add(1));
        }
    }

    fn set_quick_hint(&self, label: Option<&str>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        match label {
            Some(name) => {
                state.set_quick_hint(strings::QUICK_WILL_LABEL.into());
                state.set_quick_hint_label(name.into());
                state
                    .set_quick_hint_label_color(label_color_index(label_color(&self.labels, name)));
            }
            None => {
                state.set_quick_hint(strings::QUICK_HINT.into());
                state.set_quick_hint_label(SharedString::new());
            }
        }
    }

    fn quick_edited(&self, text: &str) {
        let parsed = parse_quick_input(text, &self.labels);
        self.set_quick_hint(parsed.label.as_deref());
    }

    fn quick_submit(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let parsed = parse_quick_input(&state.get_quick_text(), &self.labels);
        if parsed.title.trim().is_empty() {
            return;
        }
        let note = Note::new_user(
            &parsed.title,
            self.quick_project.clone(),
            parsed.label.into_iter().collect(),
            Timestamp::now(),
        );
        tracing::debug!(id = %note.id, "note created");
        self.add_note(note);
        state.set_quick_text(SharedString::new());
        self.set_quick_hint(None);
        self.refresh();
        self.scroll_to_top();
    }

    fn quick_select_project(&mut self, id: &str) {
        self.quick_project = (!id.is_empty()).then(|| id.to_owned());
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_quick_project_id(id.into());
        }
    }

    // ---- note dialog ----

    fn open_note(&mut self, id: &str) {
        let Some(index) = self.note_index(id) else {
            return;
        };
        self.flush_dialog(false);
        self.dialog = Some(self.notes[index].id.clone());
        crate::palette::remember(&mut self.recent, id, commands::MAX_RECENT);
        self.fill_dialog(true);
        self.fill_note_list();
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_dialog_open(true);
        }
    }

    /// The notes of the current view beside the open note.
    fn fill_note_list(&self) {
        let Some(open) = self.dialog.as_deref() else {
            return;
        };
        let Some(ui) = self.ui() else { return };
        let now = Timestamp::now();
        let mut open_at = -1;
        let items: Vec<NoteListItem> = self
            .shown
            .iter()
            .enumerate()
            .map(|(place, &i)| {
                let note = &self.notes[i];
                if note.id == open {
                    open_at = place as i32;
                }
                let number = self.numbers.get(&note.id).map_or("", String::as_str);
                let time = strings::card_time(note.updated_at, now, self.offset);
                NoteListItem {
                    id: note.id.as_str().into(),
                    title: note_title(note).into(),
                    untitled: note.title.trim().is_empty(),
                    status: status_index(note.status),
                    meta: format!("{number} · {time} · {}", project_name(note, &self.projects))
                        .into(),
                }
            })
            .collect();
        let state = ui.global::<AppState>();
        state.set_note_list(ModelRc::new(VecModel::from(items)));
        state.set_note_list_index(open_at);
    }

    /// Goes back from the open note to the cards, if a note is open.
    fn leave_note(&mut self) {
        if self.dialog.is_some() {
            self.close_dialog();
        }
    }

    fn dialog_set_status(&mut self, index: i32) {
        let status = usize::try_from(index)
            .ok()
            .and_then(|i| Status::ALL.get(i).copied());
        if let Some(status) = status {
            self.dialog_change(NoteEdit::Status(status));
        }
    }

    /// "Скопировать для ИИ" on the note screen: this note alone.
    fn dialog_copy_ai(&mut self) {
        self.flush_dialog(false);
        if let Some(index) = self.dialog_index() {
            self.copy_note_for_ai(index);
        }
    }

    /// One note as text for an AI, into the clipboard.
    fn copy_note_for_ai(&mut self, index: usize) {
        let note = &self.notes[index];
        let text = build_ai_text(&[AiTextItem {
            note,
            project_name: project_name(note, &self.projects),
        }]);
        match set_clipboard(&text) {
            Ok(()) => self.show_toast(strings::COPIED, Vec::new()),
            Err(err) => {
                tracing::error!("clipboard write failed: {err}");
                self.show_toast(strings::COPY_FAILED, Vec::new());
            }
        }
    }

    fn dialog_index(&self) -> Option<usize> {
        self.dialog.as_deref().and_then(|id| self.note_index(id))
    }

    /// Copies the open note into the dialog. The title and text fields are
    /// only replaced when `texts` is set, so typing is never interrupted.
    fn fill_dialog(&mut self, texts: bool) {
        let Some(index) = self.dialog_index() else {
            return;
        };
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let note = &self.notes[index];

        if texts {
            state.set_dialog_id(note.id.as_str().into());
            state.set_dialog_title(note.title.as_str().into());
            state.set_dialog_body(note.body.as_str().into());
            state.set_dialog_solution(note.solution.as_str().into());
        }
        state.set_dialog_show_solution(shows_solution(note));
        state.set_dialog_status(status_index(note.status));
        state.set_dialog_status_text(strings::status(note.status).into());
        state.set_dialog_color(note_color_index(note.color));
        state.set_dialog_pinned(note.pinned);
        state.set_dialog_archived(note.archived);

        let active = active_projects(&self.projects);
        self.dialog_projects = std::iter::once(None)
            .chain(active.iter().map(|p| Some(p.id.clone())))
            .collect();
        let names: Vec<SharedString> = std::iter::once(strings::NO_PROJECT.into())
            .chain(active.iter().map(|p| p.name.as_str().into()))
            .collect();
        state.set_dialog_project_names(ModelRc::new(VecModel::from(names)));
        let project_index = self
            .dialog_projects
            .iter()
            .position(|p| *p == note.project_id)
            .unwrap_or(0);
        state.set_dialog_project_index(project_index as i32);

        let note_labels: Vec<DialogLabel> = note
            .labels
            .iter()
            .map(|name| DialogLabel {
                name: name.as_str().into(),
                color: label_color_index(label_color(&self.labels, name)),
                active: true,
            })
            .collect();
        state.set_dialog_note_labels(ModelRc::new(VecModel::from(note_labels)));
        let all: Vec<DialogLabel> = self
            .labels
            .iter()
            .map(|l| DialogLabel {
                name: l.name.as_str().into(),
                color: label_color_index(l.color),
                active: has_label(&note.labels, &l.name),
            })
            .collect();
        state.set_dialog_all_labels(ModelRc::new(VecModel::from(all)));
        self.fill_checklist(index);
        self.fill_dialog_facts(index);
    }

    fn fill_checklist(&self, index: usize) {
        let Some(ui) = self.ui() else { return };
        let items: Vec<ChecklistItem> = parse_body(&self.notes[index].body)
            .into_iter()
            .filter_map(|line| match line {
                BodyLine::Item {
                    line,
                    text,
                    checked,
                } => Some(ChecklistItem {
                    text: text.into(),
                    checked,
                    line: line as i32,
                }),
                BodyLine::Text { .. } => None,
            })
            .collect();
        ui.global::<AppState>()
            .set_dialog_checklist(ModelRc::new(VecModel::from(items)));
    }

    /// The number, source and dates of the open note.
    fn fill_dialog_facts(&self, index: usize) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let note = &self.notes[index];
        let number = self.numbers.get(&note.id).map_or("", String::as_str);
        state.set_dialog_number(number.into());
        state.set_dialog_source(strings::source(note.source).into());
        state.set_dialog_created(strings::full_time(note.created_at, self.offset).into());
        state.set_dialog_updated(strings::full_time(note.updated_at, self.offset).into());
    }

    /// A text edit in the dialog: applied at once, written after a pause.
    fn dialog_text_edited(&mut self, edit: NoteEdit) {
        let Some(index) = self.dialog_index() else {
            return;
        };
        let body = matches!(edit, NoteEdit::Body(_));
        let saved = (!self.dialog_dirty).then(|| self.notes[index].clone());
        let labels_before = self.notes[index].labels.len();
        if self.edit_note(index, edit) {
            if saved.is_some() {
                self.dialog_base = saved;
            }
            self.dialog_dirty = true;
            if body {
                self.fill_checklist(index);
            }
            // A solution adds "Фикс": show it among the labels at once.
            if self.notes[index].labels.len() != labels_before {
                self.fill_dialog(false);
            }
            let this = self.this.clone();
            self.save_timer
                .start(TimerMode::SingleShot, SAVE_DELAY, move || {
                    with_app(&this, |app| app.flush_dialog(true));
                });
        }
    }

    /// Writes pending text edits of the dialog note.
    fn flush_dialog(&mut self, redraw: bool) {
        self.save_timer.stop();
        if !self.dialog_dirty {
            return;
        }
        self.dialog_dirty = false;
        self.dialog_base = None;
        if let Some(index) = self.dialog_index() {
            self.persist(index);
            self.fill_dialog_facts(index);
        }
        if redraw {
            self.refresh();
        }
    }

    /// Any other change made in the dialog: saved and shown at once.
    fn dialog_change(&mut self, edit: NoteEdit) {
        self.flush_dialog(false);
        let Some(index) = self.dialog_index() else {
            return;
        };
        // A checklist tick or the bug template changes the text.
        let body_before = self.notes[index].body.clone();
        if self.edit_note(index, edit) {
            self.persist(index);
            if self.notes[index].body != body_before
                && let Some(ui) = self.ui()
            {
                ui.global::<AppState>()
                    .set_dialog_body(self.notes[index].body.as_str().into());
            }
            self.fill_dialog(false);
            self.refresh();
        }
    }

    fn dialog_set_project(&mut self, index: i32) {
        let project = usize::try_from(index)
            .ok()
            .and_then(|i| self.dialog_projects.get(i).cloned());
        if let Some(project) = project {
            self.dialog_change(NoteEdit::Project(project));
        }
    }

    fn dialog_toggle_pin(&mut self) {
        if let Some(index) = self.dialog_index() {
            let pinned = !self.notes[index].pinned;
            self.dialog_change(NoteEdit::Pinned(pinned));
        }
    }

    fn dialog_toggle_archive(&mut self) {
        if let Some(index) = self.dialog_index() {
            let archived = !self.notes[index].archived;
            self.dialog_change(NoteEdit::Archived(archived));
        }
    }

    fn dialog_delete(&mut self) {
        self.flush_dialog(false);
        let Some(index) = self.dialog_index() else {
            return;
        };
        let id = self.notes[index].id.clone();
        self.close_dialog();
        self.delete_notes(vec![id]);
    }

    fn close_dialog(&mut self) {
        self.flush_dialog(false);
        self.dialog = None;
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_dialog_open(false);
        }
        self.refresh();
    }

    // ---- toast ----

    /// A message at the bottom of the window for five seconds; with notes,
    /// it offers "Отменить" to bring them back.
    fn show_toast(&mut self, text: &str, undo: Vec<String>) {
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_toast_text(text.into());
            state.set_toast_undo(!undo.is_empty());
            state.set_toast_visible(true);
        }
        self.undo_notes = undo;
        let this = self.this.clone();
        self.toast_timer
            .start(TimerMode::SingleShot, UNDO_TIME, move || {
                with_app(&this, App::hide_toast);
            });
    }

    fn hide_toast(&mut self) {
        self.toast_timer.stop();
        self.undo_notes.clear();
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_toast_visible(false);
        }
    }

    fn undo(&mut self) {
        let ids = std::mem::take(&mut self.undo_notes);
        self.edit_many(&ids, || NoteEdit::Deleted(false));
        self.hide_toast();
        self.refresh();
    }

    /// Applies one change to several notes and saves them in one go.
    fn edit_many(&mut self, ids: &[String], edit: impl Fn() -> NoteEdit) {
        let mut changed = Vec::new();
        for id in ids {
            if let Some(index) = self.note_index(id)
                && self.edit_note(index, edit())
            {
                changed.push(self.notes[index].clone());
            }
        }
        if !changed.is_empty()
            && let Err(err) = self.store.save_notes(&changed)
        {
            tracing::error!(count = changed.len(), "failed to save notes: {err}");
        }
    }

    /// Soft delete with "Удалено" and "Отменить" for five seconds.
    fn delete_notes(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        self.edit_many(&ids, || NoteEdit::Deleted(true));
        self.selected.retain(|id| !ids.contains(id));
        self.sync_selection_count();
        self.refresh();
        self.show_toast(strings::DELETED, ids);
    }

    /// A message at the bottom of the window, from outside the controller.
    pub fn notify(&mut self, text: &str) {
        self.show_toast(text, Vec::new());
    }

    // ---- view switch and board ----

    /// The board is shown rather than the grid; saved in `settings.json`.
    pub fn board(&self) -> bool {
        self.board
    }

    fn set_board(&mut self, board: bool) {
        self.leave_note();
        if self.board != board {
            self.board = board;
            self.refresh();
            self.scroll_to_top();
        }
    }

    /// A card dropped into a status column, or moved there by keyboard.
    fn board_drop(&mut self, id: &str, column: i32) {
        let status = usize::try_from(column)
            .ok()
            .and_then(|i| Status::ALL.get(i).copied());
        if let Some(status) = status {
            self.change_note(id, NoteEdit::Status(status));
        }
    }

    /// "+" in a board column: an untitled note with that status, opened.
    fn board_add(&mut self, column: i32) {
        let Some(status) = usize::try_from(column)
            .ok()
            .and_then(|i| Status::ALL.get(i).copied())
        else {
            return;
        };
        let now = Timestamp::now();
        let mut note = Note::new_user("", self.quick_project.clone(), Vec::new(), now);
        note.apply(NoteEdit::Status(status), now);
        let id = note.id.clone();
        self.add_note(note);
        self.refresh();
        self.open_note(&id);
    }

    // ---- selection ----

    fn sync_selection_count(&self) {
        if let Some(ui) = self.ui() {
            ui.global::<AppState>()
                .set_selection_count(self.selected.len() as i32);
        }
    }

    fn toggle_select(&mut self, id: &str) {
        if let Some(at) = self.selected.iter().position(|s| s == id) {
            self.selected.remove(at);
        } else if self.note_index(id).is_some() {
            self.selected.push(id.to_owned());
        }
        self.sync_selection_count();
        self.sync_slots();
    }

    fn clear_selection(&mut self) {
        if !self.selected.is_empty() {
            self.selected.clear();
            self.sync_selection_count();
            self.sync_slots();
        }
    }

    fn archive_selected(&mut self) {
        let ids = std::mem::take(&mut self.selected);
        self.edit_many(&ids, || NoteEdit::Archived(true));
        self.sync_selection_count();
        self.refresh();
    }

    fn delete_selected(&mut self) {
        let ids = self.selected.clone();
        self.delete_notes(ids);
    }

    // ---- review ----

    /// Every card waiting in "На проверку", whatever the search says.
    fn review_ids(&self) -> Vec<String> {
        let active = active_project_ids(&self.projects);
        self.notes
            .iter()
            .filter(|n| n.review_pending && is_listed(n, &active))
            .map(|n| n.id.clone())
            .collect()
    }

    fn accept_all(&mut self) {
        let ids = self.review_ids();
        self.edit_many(&ids, || NoteEdit::Accept);
        self.refresh();
    }

    fn set_confirm_delete_all(&self, open: bool) {
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_confirm_delete_all_open(open);
        }
    }

    fn confirm_delete_all(&mut self) {
        self.set_confirm_delete_all(false);
        let ids = self.review_ids();
        self.delete_notes(ids);
    }

    // ---- "Скопировать для ИИ" ----

    /// The selected notes in display order, or every note on screen when
    /// nothing is selected. All start checked.
    fn open_copy_dialog(&mut self) {
        let shown = self.shown.iter().map(|&i| &self.notes[i].id);
        let ids: Vec<String> = if self.selected.is_empty() {
            shown.cloned().collect()
        } else {
            shown
                .filter(|id| self.selected.contains(id))
                .cloned()
                .collect()
        };
        self.copy_notes = ids.into_iter().map(|id| (id, true)).collect();
        let items: Vec<CopyItem> = self
            .copy_notes
            .iter()
            .filter_map(|(id, checked)| {
                let note = &self.notes[self.note_index(id)?];
                Some(CopyItem {
                    title: note_title(note).into(),
                    labels: self.dialog_labels(&note.labels),
                    checked: *checked,
                })
            })
            .collect();
        self.copy_items.set_vec(items);
        self.fill_copy_preview();
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_copy_dialog_open(true);
        }
    }

    fn fill_copy_preview(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let checked: Vec<&Note> = self
            .copy_notes
            .iter()
            .filter(|(_, checked)| *checked)
            .filter_map(|(id, _)| self.note_index(id).map(|i| &self.notes[i]))
            .collect();
        let items: Vec<AiTextItem<'_>> = checked
            .iter()
            .map(|note| AiTextItem {
                note,
                project_name: project_name(note, &self.projects),
            })
            .collect();
        let text = build_ai_text(&items);
        let count = checked.len();
        state.set_copy_count_text(strings::copy_count(count).into());
        state.set_copy_preview(text.as_str().into());
        state.set_copy_can_copy(count > 0);
        self.copy_text = text;
        state.set_copy_empty_text(
            if self.copy_notes.is_empty() {
                strings::COPY_NO_NOTES
            } else {
                strings::COPY_NOTHING_CHECKED
            }
            .into(),
        );
    }

    fn copy_toggle(&mut self, row: i32) {
        let Ok(row) = usize::try_from(row) else {
            return;
        };
        let Some((_, checked)) = self.copy_notes.get_mut(row) else {
            return;
        };
        *checked = !*checked;
        let checked = *checked;
        if let Some(mut item) = self.copy_items.row_data(row) {
            item.checked = checked;
            self.copy_items.set_row_data(row, item);
        }
        self.fill_copy_preview();
    }

    fn close_copy_dialog(&mut self) {
        self.copy_notes.clear();
        self.copy_items.set_vec(Vec::new());
        self.copy_text.clear();
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_copy_dialog_open(false);
            state.set_copy_preview(SharedString::new());
        }
    }

    fn copy_confirm(&mut self) {
        if self.copy_text.is_empty() {
            return;
        }
        match set_clipboard(&self.copy_text) {
            Ok(()) => {
                self.close_copy_dialog();
                self.show_toast(strings::COPIED, Vec::new());
            }
            Err(err) => {
                tracing::error!("clipboard write failed: {err}");
                self.show_toast(strings::COPY_FAILED, Vec::new());
            }
        }
    }

    // ---- "Вставить от ИИ" ----

    fn open_paste_dialog(&mut self) {
        self.paste = None;
        self.paste_project = match &self.scope {
            Scope::Project(id) => Some(id.clone()),
            _ => None,
        };
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_paste_text(SharedString::new());
            state.set_paste_instruction_copied(false);
            state.set_paste_project_id(self.paste_project.clone().unwrap_or_default().into());
            state.set_paste_dialog_open(true);
        }
        self.fill_paste();
    }

    fn paste_edited(&mut self, text: &str) {
        self.paste = (!text.trim().is_empty()).then(|| parse_ai_import(text, &self.labels));
        self.fill_paste();
    }

    /// Colors the new labels will get, in the order they are created.
    fn new_label_color(&self, name: &str, import: &AiImport) -> LabelColor {
        let position = import
            .new_labels
            .iter()
            .position(|l| is_same_label(l, name))
            .unwrap_or(0);
        LabelColor::ALL[(self.custom_labels.len() + position) % LabelColor::ALL.len()]
    }

    fn fill_paste(&self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let (title, items, notices, error, count) = match &self.paste {
            None => (String::new(), Vec::new(), Vec::new(), "", 0),
            Some(Err(err)) => (
                String::new(),
                Vec::new(),
                Vec::new(),
                strings::import_error(*err),
                0,
            ),
            Some(Ok(import)) => {
                let items: Vec<PasteItem> = import
                    .notes
                    .iter()
                    .map(|card| PasteItem {
                        title: card.title.as_str().into(),
                        labels: ModelRc::new(VecModel::from(
                            card.labels
                                .iter()
                                .map(|name| {
                                    let color = match find_label(&self.labels, name) {
                                        Some(label) => label.color,
                                        None => self.new_label_color(name, import),
                                    };
                                    DialogLabel {
                                        name: name.as_str().into(),
                                        color: label_color_index(color),
                                        active: true,
                                    }
                                })
                                .collect::<Vec<_>>(),
                        )),
                    })
                    .collect();
                let notices: Vec<SharedString> = strings::paste_notices(import)
                    .into_iter()
                    .map(SharedString::from)
                    .collect();
                (
                    strings::recognised(import.notes.len()),
                    items,
                    notices,
                    "",
                    import.notes.len(),
                )
            }
        };
        state.set_paste_title(title.into());
        state.set_paste_items(ModelRc::new(VecModel::from(items)));
        state.set_paste_notices(ModelRc::new(VecModel::from(notices)));
        state.set_paste_error(error.into());
        state.set_paste_count(count as i32);
    }

    fn paste_from_clipboard(&mut self) {
        match get_clipboard() {
            Ok(text) if !text.trim().is_empty() => {
                if let Some(ui) = self.ui() {
                    ui.global::<AppState>().set_paste_text(text.as_str().into());
                }
                self.paste_edited(&text);
            }
            Ok(_) => self.show_toast(strings::CLIPBOARD_EMPTY, Vec::new()),
            Err(err) => {
                tracing::warn!("clipboard read failed: {err}");
                self.show_toast(strings::CLIPBOARD_EMPTY, Vec::new());
            }
        }
    }

    fn paste_copy_instruction(&mut self) {
        let copied = set_clipboard(AI_INSTRUCTION);
        if let Err(err) = &copied {
            tracing::error!("clipboard write failed: {err}");
            self.show_toast(strings::INSTRUCTION_FAILED, Vec::new());
        }
        if let Some(ui) = self.ui() {
            ui.global::<AppState>()
                .set_paste_instruction_copied(copied.is_ok());
        }
    }

    fn paste_select_project(&mut self, id: &str) {
        self.paste_project = (!id.is_empty()).then(|| id.to_owned());
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_paste_project_id(id.into());
        }
    }

    fn close_paste_dialog(&mut self) {
        self.paste = None;
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_paste_dialog_open(false);
            state.set_paste_text(SharedString::new());
        }
        self.fill_paste();
    }

    /// Creates the new labels and the cards, which wait in "На проверку".
    fn paste_submit(&mut self) {
        let Some(Ok(import)) = self.paste.take() else {
            return;
        };
        let now = Timestamp::now();
        let mut labels_added = false;
        for name in &import.new_labels {
            if find_label(&self.labels, name).is_some() {
                continue;
            }
            let label = CustomLabel {
                name: name.clone(),
                color: self.new_label_color(name, &import),
                created_at: now,
            };
            if let Err(err) = self.store.save_label(&label) {
                tracing::error!("failed to save label: {err}");
            }
            self.custom_labels.push(label);
            labels_added = true;
        }
        let project = self.paste_project.clone();
        let created: Vec<Note> = import
            .notes
            .into_iter()
            .map(|card| Note::new_ai(card, project.clone(), Source::AiPaste, now))
            .collect();
        if let Err(err) = self.store.save_notes(&created) {
            tracing::error!(count = created.len(), "failed to save AI cards: {err}");
        }
        tracing::info!(count = created.len(), "AI cards added for review");
        for note in created {
            let index = self.notes.len();
            self.haystacks.push(search_text(&note));
            self.by_id.insert(note.id.clone(), index);
            self.notes.push(note);
        }
        self.close_paste_dialog();
        if labels_added {
            self.labels = all_labels(&self.custom_labels);
            self.epoch += 1;
        }
        self.select_scope(3, "");
    }

    /// Note labels with their colors, for the dialogs.
    fn dialog_labels(&self, names: &[String]) -> ModelRc<DialogLabel> {
        ModelRc::new(VecModel::from(
            names
                .iter()
                .map(|name| DialogLabel {
                    name: name.as_str().into(),
                    color: label_color_index(label_color(&self.labels, name)),
                    active: true,
                })
                .collect::<Vec<_>>(),
        ))
    }

    // ---- label dialog ----

    fn open_label_dialog(&mut self, editing: Option<&str>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let (name, color, dialog) = match editing.and_then(|name| {
            self.custom_labels
                .iter()
                .find(|l| is_same_label(&l.name, name))
        }) {
            Some(label) => (
                label.name.clone(),
                label.color,
                LabelDialog::Edit(label.name.clone()),
            ),
            None => {
                let unused = LabelColor::ALL
                    .iter()
                    .copied()
                    .find(|c| !self.labels.iter().any(|l| l.color == *c))
                    .unwrap_or(LabelColor::Gray);
                (String::new(), unused, LabelDialog::New)
            }
        };
        state.set_label_dialog_editing(matches!(dialog, LabelDialog::Edit(_)));
        state.set_label_dialog_name(name.into());
        state.set_label_dialog_color(label_color_index(color));
        state.set_label_dialog_error(SharedString::new());
        state.set_label_dialog_confirm_delete(false);
        state.set_label_dialog_open(true);
        self.label_dialog = Some(dialog);
    }

    fn close_label_dialog(&mut self) {
        self.label_dialog = None;
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_label_dialog_open(false);
        }
    }

    fn save_label(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let Some(dialog) = &self.label_dialog else {
            return;
        };
        let current = match dialog {
            LabelDialog::New => None,
            LabelDialog::Edit(name) => Some(name.clone()),
        };
        let color = usize::try_from(state.get_label_dialog_color())
            .ok()
            .and_then(|i| LabelColor::ALL.get(i).copied())
            .unwrap_or(LabelColor::Gray);
        let name = match validate_label_name(
            &state.get_label_dialog_name(),
            &self.labels,
            current.as_deref(),
        ) {
            Ok(name) => name,
            Err(err) => {
                state.set_label_dialog_error(strings::label_error(err).into());
                return;
            }
        };

        let result = match current {
            None => {
                let label = CustomLabel {
                    name,
                    color,
                    created_at: Timestamp::now(),
                };
                let result = self.store.save_label(&label);
                self.custom_labels.push(label);
                result
            }
            Some(old) => {
                let Some(slot) = self
                    .custom_labels
                    .iter()
                    .position(|l| is_same_label(&l.name, &old))
                else {
                    return;
                };
                let renamed = CustomLabel {
                    name: name.clone(),
                    color,
                    created_at: self.custom_labels[slot].created_at,
                };
                let result = if old == name {
                    self.store.save_label(&renamed)
                } else {
                    // Renaming is not an edit of the notes: `updated_at` stays.
                    for note in &mut self.notes {
                        if has_label(&note.labels, &old) {
                            note.labels = rename_label(&note.labels, &old, &name);
                        }
                    }
                    if self
                        .filters
                        .label
                        .as_deref()
                        .is_some_and(|l| is_same_label(l, &old))
                    {
                        self.filters.label = Some(name.clone());
                    }
                    self.store.rename_label(&old, &renamed)
                };
                self.custom_labels[slot] = renamed;
                result
            }
        };
        if let Err(err) = result {
            tracing::error!("failed to save label: {err}");
        }
        self.labels_changed();
        self.close_label_dialog();
    }

    fn delete_label(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let Some(LabelDialog::Edit(name)) = &self.label_dialog else {
            return;
        };
        let name = name.clone();
        if !state.get_label_dialog_confirm_delete() {
            state.set_label_dialog_confirm_delete(true);
            return;
        }
        for note in &mut self.notes {
            if has_label(&note.labels, &name) {
                note.labels = remove_label(&note.labels, &name);
            }
        }
        self.custom_labels
            .retain(|l| !is_same_label(&l.name, &name));
        if self
            .filters
            .label
            .as_deref()
            .is_some_and(|l| is_same_label(l, &name))
        {
            self.filters.label = None;
        }
        if let Err(err) = self.store.delete_label(&name) {
            tracing::error!("failed to delete label: {err}");
        }
        self.labels_changed();
        self.close_label_dialog();
    }

    fn labels_changed(&mut self) {
        self.labels = all_labels(&self.custom_labels);
        self.epoch += 1;
        self.refresh();
    }

    // ---- project dialog ----

    fn open_project_dialog(&mut self, editing: Option<&str>) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let project = editing.and_then(|id| self.projects.iter().find(|p| p.id == id));
        state.set_project_dialog_editing(project.is_some());
        state.set_project_dialog_name(project.map(|p| p.name.as_str()).unwrap_or("").into());
        state.set_project_dialog_error(SharedString::new());
        // "Поделиться": the user's own project, with a spreadsheet connected.
        state.set_project_dialog_can_share(
            self.credentials.is_some()
                && project.is_some_and(|p| !p.removed && p.role == devnotes_core::Role::Owner),
        );
        state.set_project_dialog_open(true);
        self.project_dialog = Some(match project {
            Some(p) => ProjectDialog::Edit(p.id.clone()),
            None => ProjectDialog::New,
        });
    }

    /// "Поделиться" in the project dialog: opens that project and its
    /// share dialog.
    fn project_dialog_share(&mut self) {
        let Some(ProjectDialog::Edit(id)) = self.project_dialog.take() else {
            return;
        };
        self.close_project_dialog();
        self.select_scope(4, &id);
        self.open_share();
    }

    fn close_project_dialog(&mut self) {
        self.project_dialog = None;
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_project_dialog_open(false);
        }
    }

    fn save_project(&mut self) {
        let Some(ui) = self.ui() else { return };
        let state = ui.global::<AppState>();
        let name = match validate_project_name(&state.get_project_dialog_name()) {
            Ok(name) => name,
            Err(err) => {
                state.set_project_dialog_error(strings::project_error(err).into());
                return;
            }
        };
        let index = match &self.project_dialog {
            None => return,
            Some(ProjectDialog::New) => {
                let project = new_local_project(name, &self.projects, Timestamp::now());
                self.projects.push(project);
                self.projects.len() - 1
            }
            Some(ProjectDialog::Edit(id)) => {
                let Some(index) = self.projects.iter().position(|p| &p.id == id) else {
                    return;
                };
                self.projects[index].name = name;
                index
            }
        };
        if let Err(err) = self.store.save_project(&self.projects[index]) {
            tracing::error!("failed to save project: {err}");
        }
        self.epoch += 1;
        self.close_project_dialog();
        self.refresh();
    }

    fn remove_project(&mut self) {
        let Some(ProjectDialog::Edit(id)) = &self.project_dialog else {
            return;
        };
        let id = id.clone();
        if let Some(project) = self.projects.iter_mut().find(|p| p.id == id) {
            project.removed = true;
            if let Err(err) = self.store.save_project(project) {
                tracing::error!("failed to remove project: {err}");
            }
        }
        if self.scope == Scope::Project(id.clone()) {
            self.scope = Scope::All;
        }
        if self.quick_project.as_deref() == Some(id.as_str()) {
            self.quick_project = None;
        }
        self.epoch += 1;
        self.close_project_dialog();
        self.refresh();
    }
}

/// What the app does with the native window's events; called by the one
/// winit hook in `crate::window`.
pub fn window_events(
    app: &Rc<RefCell<App>>,
) -> impl FnMut(&slint::winit_030::winit::event::WindowEvent) + 'static {
    let weak = Rc::downgrade(app);
    move |event| sync::window_event(&weak, event)
}

/// Runs `f` on the app. When the app is busy (a callback fired while Rust
/// was updating the window), `f` runs right after instead.
fn with_app(app: &Weak<RefCell<App>>, f: impl FnOnce(&mut App) + 'static) {
    let Some(strong) = app.upgrade() else { return };
    match strong.try_borrow_mut() {
        Ok(mut app) => f(&mut app),
        Err(_) => {
            let weak = Rc::downgrade(&strong);
            Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = weak.upgrade() {
                    f(&mut app.borrow_mut());
                }
            });
        }
    }
}

/// Wires the interface's callbacks to the app.
fn connect(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    let state = ui.global::<AppState>();
    let weak = Rc::downgrade(app);
    macro_rules! on {
        ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = weak.clone();
            state.$setter(move |$($arg),*| {
                with_app(&weak, move |$app: &mut App| $body);
            });
        }};
    }
    // A change to the data first picks up what the other process wrote.
    macro_rules! on_change {
        ($setter:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {
            on!($setter, |$app $(, $arg)*| {
                $app.sync_external();
                $body;
                $app.nudge_sync()
            })
        };
    }

    on!(on_select_scope, |a, kind, id| a.select_scope(kind, &id));
    on!(on_toggle_status_filter, |a, index| a
        .toggle_status_filter(index));
    on!(on_toggle_label_filter, |a, name| a
        .toggle_label_filter(&name));
    on!(on_new_project, |a| a.open_project_dialog(None));
    on!(on_edit_project, |a, id| a.open_project_dialog(Some(&id)));
    on!(on_new_label, |a| a.open_label_dialog(None));
    on!(on_edit_label, |a, name| a.open_label_dialog(Some(&name)));

    on!(on_search_edited, |a, text| a.search(&text));
    on!(on_new_note, |a| a.new_note());

    on!(on_quick_edited, |a, text| a.quick_edited(&text));
    on_change!(on_quick_submit, |a| a.quick_submit());
    on!(on_quick_select_project, |a, id| a.quick_select_project(&id));

    on!(on_grid_viewport, |a, width, height, top| a
        .grid_viewport(width, height, top));
    on_change!(on_open_note, |a, id| a.open_note(&id));
    on_change!(on_cycle_status, |a, id| a
        .change_note(&id, NoteEdit::CycleStatus));
    on_change!(on_toggle_check, |a, id, line| {
        if let Ok(line) = usize::try_from(line) {
            a.change_note(&id, NoteEdit::ToggleChecklistLine(line));
        }
    });

    on!(on_dialog_title_edited, |a, text| a
        .dialog_text_edited(NoteEdit::Title(text.into())));
    on!(on_dialog_body_edited, |a, text| a
        .dialog_text_edited(NoteEdit::Body(text.into())));
    on!(on_dialog_solution_edited, |a, text| a
        .dialog_text_edited(NoteEdit::Solution(text.into())));
    on_change!(on_dialog_cycle_status, |a| a
        .dialog_change(NoteEdit::CycleStatus));
    on_change!(on_dialog_toggle_label, |a, name| a
        .dialog_change(NoteEdit::ToggleLabel(name.into())));
    on_change!(on_dialog_set_color, |a, index| {
        let color = usize::try_from(index)
            .ok()
            .and_then(|i| NoteColor::ALL.get(i).copied());
        if let Some(color) = color {
            a.dialog_change(NoteEdit::Color(color));
        }
    });
    on_change!(on_dialog_toggle_pin, |a| a.dialog_toggle_pin());
    on_change!(on_dialog_toggle_archive, |a| a.dialog_toggle_archive());
    on_change!(on_dialog_delete, |a| a.dialog_delete());
    on_change!(on_dialog_set_project, |a, index| a
        .dialog_set_project(index));
    on_change!(on_dialog_toggle_check, |a, line| {
        if let Ok(line) = usize::try_from(line) {
            a.dialog_change(NoteEdit::ToggleChecklistLine(line));
        }
    });
    on!(on_dialog_close, |a| a.close_dialog());
    on_change!(on_dialog_set_status, |a, index| a.dialog_set_status(index));
    on!(on_dialog_copy_ai, |a| a.dialog_copy_ai());

    on_change!(on_toast_undo_clicked, |a| a.undo());

    on!(on_set_board, |a, board| a.set_board(board));
    on_change!(on_board_drop, |a, id, column| a.board_drop(&id, column));
    on_change!(on_board_add, |a, column| a.board_add(column));

    on!(on_toggle_select, |a, id| a.toggle_select(&id));
    on!(on_clear_selection, |a| a.clear_selection());
    on_change!(on_archive_selected, |a| a.archive_selected());
    on_change!(on_delete_selected, |a| a.delete_selected());

    on_change!(on_review_set_project, |a, id, project| a.change_note(
        &id,
        NoteEdit::Project((!project.is_empty()).then(|| project.to_string()))
    ));
    on_change!(on_accept_note, |a, id| a.change_note(&id, NoteEdit::Accept));
    on_change!(on_delete_note, |a, id| a.delete_notes(vec![id.into()]));
    on_change!(on_accept_all, |a| a.accept_all());
    on!(on_delete_all, |a| a.set_confirm_delete_all(true));
    on_change!(on_confirm_delete_all, |a| a.confirm_delete_all());
    on!(on_cancel_delete_all, |a| a.set_confirm_delete_all(false));

    on!(on_open_copy_dialog, |a| a.open_copy_dialog());
    on!(on_copy_toggle, |a, row| a.copy_toggle(row));
    on!(on_copy_confirm, |a| a.copy_confirm());
    on!(on_copy_cancel, |a| a.close_copy_dialog());

    on!(on_open_paste_dialog, |a| a.open_paste_dialog());
    on!(on_paste_edited, |a, text| a.paste_edited(&text));
    on!(on_paste_from_clipboard, |a| a.paste_from_clipboard());
    on!(on_paste_copy_instruction, |a| a.paste_copy_instruction());
    on!(on_paste_select_project, |a, id| a.paste_select_project(&id));
    on_change!(on_paste_submit, |a| a.paste_submit());
    on!(on_paste_cancel, |a| a.close_paste_dialog());

    on_change!(on_label_dialog_save, |a| a.save_label());
    on_change!(on_label_dialog_delete, |a| a.delete_label());
    on!(on_label_dialog_cancel, |a| a.close_label_dialog());

    on_change!(on_project_dialog_save, |a| a.save_project());
    on_change!(on_project_dialog_remove, |a| a.remove_project());
    on!(on_project_dialog_cancel, |a| a.close_project_dialog());
    on!(on_project_dialog_share, |a| a.project_dialog_share());
}

/// The note open in the dialog changed in the other process while the user
/// had unsaved typing: the text fields the user changed since `base` (the
/// last saved state) keep the user's text, everything else comes from
/// `fresh`, and the bug rules run on the result.
fn merge_dialog_edits(fresh: &Note, typed: &Note, base: Option<&Note>) -> Note {
    let Some(base) = base else {
        return typed.clone();
    };
    let mut merged = fresh.clone();
    if typed.title != base.title {
        merged.title.clone_from(&typed.title);
    }
    if typed.body != base.body {
        merged.body.clone_from(&typed.body);
    }
    if typed.solution != base.solution {
        merged.solution.clone_from(&typed.solution);
    }
    apply_bug_rules(Some(fresh), &mut merged);
    merged.updated_at = merged.updated_at.max(typed.updated_at);
    merged
}

/// The color of a project's square in the sidebar, an index into the label
/// palette, by the project's place in the list: neighbours never share a
/// color. Not stored.
fn project_color(place: usize) -> i32 {
    // Blue, violet, amber, teal, pink, green, red, gray (LabelColor order).
    const ORDER: [i32; 8] = [2, 0, 3, 7, 6, 4, 1, 5];
    ORDER[place % ORDER.len()]
}

/// The first letter or digit of a name, upper-cased: "мой сайт" → "М".
fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .or_else(|| name.chars().find(|c| !c.is_whitespace()))
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

fn local_date(offset: UtcOffset) -> Date {
    Timestamp::now().datetime().to_offset(offset).date()
}

fn project_name<'a>(note: &Note, projects: &'a [Project]) -> &'a str {
    note.project_id
        .as_deref()
        .and_then(|id| projects.iter().find(|p| p.id == id))
        .map_or(strings::NO_PROJECT, |p| p.name.as_str())
}

/// The prefix of a project's note numbers: the first letters of the first
/// two words ("Rogue Keep" → "RK"), or the first two letters of a single
/// word ("Платформер" → "ПЛ").
fn project_prefix(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let letters: String = match words.as_slice() {
        [] => String::new(),
        [word] => word.chars().take(2).collect(),
        [first, second, ..] => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .collect(),
    };
    letters.to_uppercase()
}

/// Display numbers: each note's place among its project's notes by the
/// time it was created, "RK-41". Deleted notes keep their places, so
/// deleting one does not renumber the others. Not stored anywhere.
fn note_numbers(notes: &[Note], projects: &[Project]) -> HashMap<String, String> {
    let mut groups: HashMap<Option<&str>, Vec<&Note>> = HashMap::new();
    for note in notes {
        groups
            .entry(note.project_id.as_deref())
            .or_default()
            .push(note);
    }
    let mut numbers = HashMap::with_capacity(notes.len());
    for (project, mut group) in groups {
        let prefix = project
            .and_then(|id| projects.iter().find(|p| p.id == id))
            .map(|p| project_prefix(&p.name))
            .unwrap_or_default();
        group.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        for (place, note) in group.into_iter().enumerate() {
            numbers.insert(note.id.clone(), strings::note_number(&prefix, place + 1));
        }
    }
    numbers
}

fn note_title(note: &Note) -> &str {
    match note.title.trim() {
        "" => strings::UNTITLED,
        title => title,
    }
}

fn set_clipboard(text: &str) -> Result<(), arboard::Error> {
    arboard::Clipboard::new()?.set_text(text)
}

fn get_clipboard() -> Result<String, arboard::Error> {
    arboard::Clipboard::new()?.get_text()
}

fn string_model(lines: &[String]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(
        lines
            .iter()
            .map(|l| SharedString::from(l.as_str()))
            .collect::<Vec<_>>(),
    ))
}

fn position_of<T: Copy + PartialEq>(all: &[T], value: T) -> i32 {
    all.iter().position(|v| *v == value).map_or(0, |i| i as i32)
}

fn status_index(status: Status) -> i32 {
    position_of(Status::ALL, status)
}

fn label_color_index(color: LabelColor) -> i32 {
    position_of(LabelColor::ALL, color)
}

fn note_color_index(color: NoteColor) -> i32 {
    position_of(NoteColor::ALL, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(iso: &str) -> Timestamp {
        Timestamp::parse(iso).expect("valid")
    }

    #[test]
    fn projects_are_marked_by_their_first_letter() {
        assert_eq!(initial("мой сайт"), "М");
        assert_eq!(initial("  «Игра»"), "И");
        assert_eq!(initial("3D-движок"), "3");
        assert_eq!(initial("★"), "★");
        assert_eq!(initial(""), "");
    }

    #[test]
    fn number_prefix_takes_two_words_or_two_letters() {
        assert_eq!(project_prefix("Rogue Keep"), "RK");
        assert_eq!(project_prefix("Платформер"), "ПЛ");
        assert_eq!(project_prefix("сайт студии 2026"), "СС");
        assert_eq!(project_prefix("«Игра»"), "ИГ");
        assert_eq!(project_prefix("★"), "");
    }

    #[test]
    fn notes_are_numbered_per_project_by_creation_time() {
        let project = new_local_project("Rogue Keep".into(), &[], at("2026-01-01T00:00:00Z"));
        let note = |title: &str, project_id: Option<&str>, created: &str| {
            Note::new_user(
                title,
                project_id.map(str::to_owned),
                Vec::new(),
                at(created),
            )
        };
        let mut deleted = note("b", Some(&project.id), "2026-01-02T00:00:00Z");
        deleted.deleted = true;
        let notes = vec![
            note("c", Some(&project.id), "2026-01-03T00:00:00Z"),
            deleted,
            note("a", Some(&project.id), "2026-01-01T00:00:00Z"),
            note("loose", None, "2026-01-05T00:00:00Z"),
        ];
        let numbers = note_numbers(&notes, std::slice::from_ref(&project));
        assert_eq!(numbers[&notes[2].id], "RK-1");
        // A deleted note keeps its place: the next one stays RK-3.
        assert_eq!(numbers[&notes[1].id], "RK-2");
        assert_eq!(numbers[&notes[0].id], "RK-3");
        assert_eq!(numbers[&notes[3].id], "#1");
    }

    #[test]
    fn typing_survives_a_change_from_the_other_process() {
        let mut base = Note::new_user(
            "Утечка",
            None,
            vec!["Баг".into()],
            at("2026-12-03T10:00:00.000Z"),
        );
        base.body = "Старый текст".into();
        // The user typed a new text and has not saved it yet.
        let mut typed = base.clone();
        typed.body = "Новый текст".into();
        typed.updated_at = at("2026-12-03T10:00:05.000Z");
        // Meanwhile Claude Code marked the bug done and wrote a solution.
        let mut fresh = base.clone();
        fresh.status = Status::Done;
        fresh.solution = "Отписка от событий".into();
        fresh.labels = vec!["Баг".into(), "Фикс".into()];
        fresh.updated_at = at("2026-12-03T10:00:03.000Z");

        let merged = merge_dialog_edits(&fresh, &typed, Some(&base));
        assert_eq!(merged.body, "Новый текст");
        assert_eq!(merged.status, Status::Done);
        assert_eq!(merged.solution, "Отписка от событий");
        assert_eq!(merged.labels, ["Баг", "Фикс"]);
        assert_eq!(merged.updated_at, typed.updated_at);
    }

    #[test]
    fn typed_solution_wins_and_adds_the_fix_label() {
        let base = Note::new_user(
            "Утечка",
            None,
            vec!["Баг".into()],
            at("2026-12-03T10:00:00.000Z"),
        );
        let mut typed = base.clone();
        typed.solution = "Моё решение".into();
        let mut fresh = base.clone();
        fresh.status = Status::Wip;

        let merged = merge_dialog_edits(&fresh, &typed, Some(&base));
        assert_eq!(merged.solution, "Моё решение");
        assert_eq!(merged.status, Status::Wip);
        assert_eq!(merged.labels, ["Баг", "Фикс"]);
    }
}
