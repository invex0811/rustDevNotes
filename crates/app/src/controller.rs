//! The window's logic: keeps the notes in memory, answers the interface's
//! callbacks, saves every change to SQLite and feeds the grid only the cards
//! that are on screen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use devnotes_core::checklist::{BodyLine, parse_body};
use devnotes_core::labels::{
    Label, all_labels, has_label, is_same_label, label_color, remove_label, rename_label,
    validate_label_name,
};
use devnotes_core::project::{
    active_projects, is_shared, new_local_project, validate_project_name,
};
use devnotes_core::quick_input::parse_quick_input;
use devnotes_core::selectors::{Filters, Query, Scope, count_notes, search_text, select_notes};
use devnotes_core::timestamp::note_day;
use devnotes_core::{
    CustomLabel, LabelColor, Note, NoteColor, NoteEdit, Project, Source, Status, Timestamp,
};
use devnotes_store::Store;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use time::{Date, UtcOffset};

use crate::grid::{self, BadgeKind, CardContent, CardInput, Placement, PreviewLine};
use crate::strings;
use crate::text::{FontKind, TextMeasure};
use crate::{
    AppState, AppWindow, BadgeData, CardData, ChecklistItem, ChipItem, DialogLabel, LabelItem,
    PreviewLineData, ProjectItem,
};

/// Text edits in the note dialog are written after this pause in typing.
const SAVE_DELAY: Duration = Duration::from_millis(400);
/// How long "Удалено" with "Отменить" stays on screen.
const UNDO_TIME: Duration = Duration::from_secs(5);
/// Cards are prepared this far above and below the visible area.
const OVERSCAN: f32 = 600.0;

/// What a measured card depends on besides the note's id.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CardKey {
    updated_at: Timestamp,
    width: f32,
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
    custom_labels: Vec<CustomLabel>,
    labels: Vec<Label>,
    projects: Vec<Project>,

    scope: Scope,
    filters: Filters,
    quick_project: Option<String>,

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

    sidebar_projects: Vec<ProjectItem>,
    sidebar_labels: Vec<LabelItem>,
    quick_chips: Vec<ChipItem>,

    dialog: Option<String>,
    dialog_projects: Vec<Option<String>>,
    dialog_dirty: bool,
    save_timer: Timer,
    toast_timer: Timer,
    undo_note: Option<String>,
    label_dialog: Option<LabelDialog>,
    project_dialog: Option<ProjectDialog>,
}

impl App {
    /// Loads the data, connects every callback and fills the window.
    pub fn start(ui: &AppWindow, store: Store) -> anyhow::Result<Rc<RefCell<App>>> {
        let notes = store.load_notes()?;
        let custom_labels = store.load_labels()?;
        let projects = store.load_projects()?;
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

        let app = App {
            ui: ui.as_weak(),
            this: Weak::new(),
            store,
            offset,
            notes,
            haystacks,
            by_id,
            custom_labels,
            labels,
            projects,
            scope: Scope::All,
            filters: Filters::default(),
            quick_project: None,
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
            sidebar_projects: Vec::new(),
            sidebar_labels: Vec::new(),
            quick_chips: Vec::new(),
            dialog: None,
            dialog_projects: Vec::new(),
            dialog_dirty: false,
            save_timer: Timer::default(),
            toast_timer: Timer::default(),
            undo_note: None,
            label_dialog: None,
            project_dialog: None,
        };
        let app = Rc::new_cyclic(|this| {
            let mut app = app;
            app.this = this.clone();
            RefCell::new(app)
        });
        connect(ui, &app);
        {
            let mut a = app.borrow_mut();
            a.set_quick_hint(None);
            a.refresh();
        }
        Ok(app)
    }

    /// Writes whatever is still waiting; called when the window closes.
    pub fn shutdown(&mut self) {
        self.flush_dialog(false);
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

    // ---- view: selection, layout, visible cards, sidebar ----

    fn refresh(&mut self) {
        self.select();
        self.relayout();
        self.sync_sidebar();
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
        if width >= 1.0 {
            let (count, column_width) = grid::columns(width);
            let shown = std::mem::take(&mut self.shown);
            let heights: Vec<f32> = shown
                .iter()
                .map(|&i| self.card(i, column_width).content.height)
                .collect();
            self.shown = shown;
            let (placements, total) = grid::masonry(&heights, count, column_width);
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
        self.sync_empty_state();
        self.sync_slots();
    }

    /// The measured card for `notes[index]` at `width`, from the cache when
    /// nothing it depends on has changed.
    fn card(&mut self, index: usize, width: f32) -> &CachedCard {
        let note = &self.notes[index];
        let key = CardKey {
            updated_at: note.updated_at,
            width,
            epoch: self.epoch,
        };
        let fresh = self.cards.get(&note.id).is_some_and(|c| c.key == key);
        if !fresh {
            let content = grid::measure_card(
                &self.measure,
                &CardInput {
                    note,
                    labels: &self.labels,
                    status_text: strings::status(note.status),
                    untitled_text: strings::UNTITLED,
                    footer: card_footer(note, &self.projects, self.offset),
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
        let empty = self.shown.is_empty();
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
                Scope::Review => (strings::EMPTY_TITLE, ""),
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
                status: match b.kind {
                    BadgeKind::Status(s) => status_index(s),
                    BadgeKind::Label(_) => -1,
                },
                color: match b.kind {
                    BadgeKind::Label(c) => label_color_index(c),
                    BadgeKind::Status(_) => 0,
                },
            })
            .collect();
        CardData {
            id: note.id.as_str().into(),
            shown: true,
            x: p.x,
            y: p.y,
            width: self.grid.column_width,
            height: content.height,
            color: note_color_index(note.color),
            pinned: note.pinned,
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
            footer: content.footer.as_str().into(),
            footer_y: content.footer_y,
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
        state.set_scope_project_id(project_id.into());
        state.set_scope_title(title.into());
        state.set_count_all(counts.all as i32);
        state.set_count_inbox(counts.inbox as i32);
        state.set_count_archive(counts.archive as i32);
        state.set_count_review(counts.review as i32);
        state.set_status_counts(ModelRc::new(VecModel::from(
            counts
                .statuses
                .iter()
                .map(|&c| c as i32)
                .collect::<Vec<_>>(),
        )));
        state.set_filter_status(self.filters.status.map_or(-1, status_index));
        state.set_filter_label(self.filters.label.clone().unwrap_or_default().into());

        let active = active_projects(&self.projects);
        let projects: Vec<ProjectItem> = active
            .iter()
            .map(|p| ProjectItem {
                id: p.id.as_str().into(),
                name: p.name.as_str().into(),
                count: counts.project(&p.id) as i32,
                shared: is_shared(p),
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

    fn scroll_to_top(&self) {
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_scroll_token(state.get_scroll_token().wrapping_add(1));
        }
    }

    // ---- callbacks: sidebar, search, grid ----

    fn select_scope(&mut self, kind: i32, project_id: &str) {
        self.scope = match kind {
            1 => Scope::Inbox,
            2 => Scope::Archive,
            3 => Scope::Review,
            4 => Scope::Project(project_id.to_owned()),
            _ => Scope::All,
        };
        // "В проект" follows the open project.
        self.quick_project = match &self.scope {
            Scope::Project(id) => Some(id.clone()),
            _ => None,
        };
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
        self.fill_dialog(true);
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_dialog_open(true);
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
        }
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
        self.fill_dialog_footer(index);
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

    fn fill_dialog_footer(&self, index: usize) {
        let Some(ui) = self.ui() else { return };
        let note = &self.notes[index];
        let day = note_day(note.updated_at, Timestamp::now(), self.offset);
        let mut footer = format!("{} {}", strings::CHANGED, strings::note_day(day));
        if note.source != Source::User {
            footer.push_str(" · ");
            footer.push_str(strings::CREATED_BY_AI);
        }
        ui.global::<AppState>().set_dialog_footer(footer.into());
    }

    /// A text edit in the dialog: applied at once, written after a pause.
    fn dialog_text_edited(&mut self, edit: NoteEdit) {
        let Some(index) = self.dialog_index() else {
            return;
        };
        let body = matches!(edit, NoteEdit::Body(_));
        if self.edit_note(index, edit) {
            self.dialog_dirty = true;
            if body {
                self.fill_checklist(index);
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
        if let Some(index) = self.dialog_index() {
            self.persist(index);
            self.fill_dialog_footer(index);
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
        let body = matches!(edit, NoteEdit::ToggleChecklistLine(_));
        if self.edit_note(index, edit) {
            self.persist(index);
            if body && let Some(ui) = self.ui() {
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
        if self.edit_note(index, NoteEdit::Deleted(true)) {
            self.persist(index);
        }
        self.close_dialog();
        self.show_undo(id);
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

    fn show_undo(&mut self, id: String) {
        self.undo_note = Some(id);
        if let Some(ui) = self.ui() {
            let state = ui.global::<AppState>();
            state.set_toast_text(strings::DELETED.into());
            state.set_toast_undo(true);
            state.set_toast_visible(true);
        }
        let this = self.this.clone();
        self.toast_timer
            .start(TimerMode::SingleShot, UNDO_TIME, move || {
                with_app(&this, App::hide_toast);
            });
    }

    fn hide_toast(&mut self) {
        self.toast_timer.stop();
        self.undo_note = None;
        if let Some(ui) = self.ui() {
            ui.global::<AppState>().set_toast_visible(false);
        }
    }

    fn undo(&mut self) {
        if let Some(id) = self.undo_note.take() {
            self.change_note(&id, NoteEdit::Deleted(false));
        }
        self.hide_toast();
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
        state.set_project_dialog_open(true);
        self.project_dialog = Some(match project {
            Some(p) => ProjectDialog::Edit(p.id.clone()),
            None => ProjectDialog::New,
        });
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

    on!(on_quick_edited, |a, text| a.quick_edited(&text));
    on!(on_quick_submit, |a| a.quick_submit());
    on!(on_quick_select_project, |a, id| a.quick_select_project(&id));

    on!(on_grid_viewport, |a, width, height, top| a
        .grid_viewport(width, height, top));
    on!(on_open_note, |a, id| a.open_note(&id));
    on!(on_cycle_status, |a, id| a
        .change_note(&id, NoteEdit::CycleStatus));
    on!(on_toggle_check, |a, id, line| {
        if let Ok(line) = usize::try_from(line) {
            a.change_note(&id, NoteEdit::ToggleChecklistLine(line));
        }
    });

    on!(on_dialog_title_edited, |a, text| a
        .dialog_text_edited(NoteEdit::Title(text.into())));
    on!(on_dialog_body_edited, |a, text| a
        .dialog_text_edited(NoteEdit::Body(text.into())));
    on!(on_dialog_cycle_status, |a| a
        .dialog_change(NoteEdit::CycleStatus));
    on!(on_dialog_toggle_label, |a, name| a
        .dialog_change(NoteEdit::ToggleLabel(name.into())));
    on!(on_dialog_set_color, |a, index| {
        let color = usize::try_from(index)
            .ok()
            .and_then(|i| NoteColor::ALL.get(i).copied());
        if let Some(color) = color {
            a.dialog_change(NoteEdit::Color(color));
        }
    });
    on!(on_dialog_toggle_pin, |a| a.dialog_toggle_pin());
    on!(on_dialog_toggle_archive, |a| a.dialog_toggle_archive());
    on!(on_dialog_delete, |a| a.dialog_delete());
    on!(on_dialog_set_project, |a, index| a
        .dialog_set_project(index));
    on!(on_dialog_toggle_check, |a, line| {
        if let Ok(line) = usize::try_from(line) {
            a.dialog_change(NoteEdit::ToggleChecklistLine(line));
        }
    });
    on!(on_dialog_close, |a| a.close_dialog());

    on!(on_toast_undo_clicked, |a| a.undo());

    on!(on_label_dialog_save, |a| a.save_label());
    on!(on_label_dialog_delete, |a| a.delete_label());
    on!(on_label_dialog_cancel, |a| a.close_label_dialog());

    on!(on_project_dialog_save, |a| a.save_project());
    on!(on_project_dialog_remove, |a| a.remove_project());
    on!(on_project_dialog_cancel, |a| a.close_project_dialog());
}

fn local_date(offset: UtcOffset) -> Date {
    Timestamp::now().datetime().to_offset(offset).date()
}

/// "Платформер · сегодня".
fn card_footer(note: &Note, projects: &[Project], offset: UtcOffset) -> String {
    let project = note
        .project_id
        .as_deref()
        .and_then(|id| projects.iter().find(|p| p.id == id))
        .map_or(strings::NO_PROJECT, |p| p.name.as_str());
    let day = note_day(note.updated_at, Timestamp::now(), offset);
    format!("{project} · {}", strings::note_day(day))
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
