//! Which notes a view shows, in what order, and the sidebar counters.

use std::collections::{HashMap, HashSet};

use crate::labels::{has_label, label_key};
use crate::model::{Note, Project, Status};

/// The part of the notes the user is looking at.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    /// Notes without a single label.
    Inbox,
    Archive,
    /// AI cards not accepted yet; hidden everywhere else.
    Review,
    Project(String),
    /// Notes outside every project ("Без проекта").
    NoProject,
}

/// Sidebar filters and search. At most one status and one label at a time.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filters {
    pub status: Option<Status>,
    pub label: Option<String>,
    pub query: String,
}

/// Ids of projects that are in the list (not removed).
pub fn active_project_ids(projects: &[Project]) -> HashSet<&str> {
    projects
        .iter()
        .filter(|p| !p.removed)
        .map(|p| p.id.as_str())
        .collect()
}

/// Notes the app works with at all: not deleted and not in a removed project.
pub fn is_listed(note: &Note, active_projects: &HashSet<&str>) -> bool {
    !note.deleted
        && note
            .project_id
            .as_deref()
            .is_none_or(|id| active_projects.contains(id))
}

/// Whether a listed note belongs to the scope.
pub fn is_in_scope(note: &Note, scope: &Scope) -> bool {
    if let Scope::Review = scope {
        return note.review_pending;
    }
    if note.review_pending {
        return false;
    }
    match scope {
        Scope::All => !note.archived,
        Scope::Inbox => !note.archived && note.labels.is_empty(),
        Scope::Archive => note.archived,
        Scope::Project(id) => !note.archived && note.project_id.as_deref() == Some(id),
        Scope::NoProject => !note.archived && note.project_id.is_none(),
        Scope::Review => unreachable!("handled above"),
    }
}

/// A search query prepared once per keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query(String);

impl Query {
    pub fn new(text: &str) -> Self {
        Self(text.trim().to_lowercase())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Case-insensitive search in title, body and "Как починил".
    pub fn matches(&self, note: &Note) -> bool {
        self.is_empty()
            || [&note.title, &note.body, &note.solution]
                .into_iter()
                .any(|text| text.to_lowercase().contains(&self.0))
    }

    /// Same as [`Query::matches`] against text already lowercased by the caller
    /// (title, body and solution joined), for callers that cache it.
    pub fn matches_lowered(&self, haystack: &str) -> bool {
        self.is_empty() || haystack.contains(&self.0)
    }
}

/// Lowercased searchable text of a note, for [`Query::matches_lowered`].
pub fn search_text(note: &Note) -> String {
    let mut text =
        String::with_capacity(note.title.len() + note.body.len() + note.solution.len() + 2);
    for part in [&note.title, &note.body, &note.solution] {
        text.push_str(&part.to_lowercase());
        text.push('\u{1}');
    }
    text
}

/// Display order: pinned first, then newest by creation. Editing a note must
/// not move its card, so `updated_at` plays no part. "На проверку" ignores
/// pinning.
pub fn sort_indices(notes: &[Note], indices: &mut [usize], scope: &Scope) {
    let review = matches!(scope, Scope::Review);
    indices.sort_by(|&a, &b| {
        let (a, b) = (&notes[a], &notes[b]);
        let pinned = if review {
            std::cmp::Ordering::Equal
        } else {
            b.pinned.cmp(&a.pinned)
        };
        pinned
            .then(b.created_at.cmp(&a.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Indices of the notes a view shows, in display order. `matches` decides the
/// search part, so callers can use cached lowercase text.
pub fn select_notes(
    notes: &[Note],
    projects: &[Project],
    scope: &Scope,
    filters: &Filters,
    matches: impl Fn(usize, &Note) -> bool,
) -> Vec<usize> {
    let active = active_project_ids(projects);
    let mut indices: Vec<usize> = notes
        .iter()
        .enumerate()
        .filter(|(i, note)| {
            is_listed(note, &active)
                && is_in_scope(note, scope)
                && filters.status.is_none_or(|s| note.status == s)
                && filters
                    .label
                    .as_deref()
                    .is_none_or(|l| has_label(&note.labels, l))
                && matches(*i, note)
        })
        .map(|(i, _)| i)
        .collect();
    sort_indices(notes, &mut indices, scope);
    indices
}

/// Sidebar counters.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Counts {
    pub all: usize,
    pub inbox: usize,
    pub archive: usize,
    pub review: usize,
    pub projects: HashMap<String, usize>,
    /// Notes outside every project.
    pub no_project: usize,
    /// Inside the current scope: new, wip, done.
    pub statuses: [usize; 3],
    /// Inside the current scope, keyed by [`label_key`].
    pub labels: HashMap<String, usize>,
}

impl Counts {
    pub fn status(&self, status: Status) -> usize {
        self.statuses[status_index(status)]
    }

    pub fn label(&self, name: &str) -> usize {
        self.labels.get(&label_key(name)).copied().unwrap_or(0)
    }

    pub fn project(&self, id: &str) -> usize {
        self.projects.get(id).copied().unwrap_or(0)
    }
}

fn status_index(status: Status) -> usize {
    match status {
        Status::New => 0,
        Status::Wip => 1,
        Status::Done => 2,
    }
}

/// Counts for the sidebar: area totals, and statuses and labels inside `scope`.
pub fn count_notes(notes: &[Note], projects: &[Project], scope: &Scope) -> Counts {
    let active = active_project_ids(projects);
    let mut counts = Counts::default();
    for note in notes.iter().filter(|n| is_listed(n, &active)) {
        if note.review_pending {
            counts.review += 1;
        } else if note.archived {
            counts.archive += 1;
        } else {
            counts.all += 1;
            if note.labels.is_empty() {
                counts.inbox += 1;
            }
            match &note.project_id {
                Some(id) => *counts.projects.entry(id.clone()).or_default() += 1,
                None => counts.no_project += 1,
            }
        }
        if is_in_scope(note, scope) {
            counts.statuses[status_index(note.status)] += 1;
            let mut seen: HashSet<String> = HashSet::new();
            for label in &note.labels {
                let key = label_key(label);
                if seen.insert(key.clone()) {
                    *counts.labels.entry(key).or_default() += 1;
                }
            }
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NoteColor, Role, Source};
    use crate::timestamp::Timestamp;

    fn ts(day: u32) -> Timestamp {
        Timestamp::parse(&format!("2026-11-{day:02}T10:00:00.000Z")).expect("valid")
    }

    fn note(id: &str, day: u32) -> Note {
        Note {
            id: id.into(),
            project_id: None,
            title: format!("Заметка {id}"),
            body: String::new(),
            status: Status::New,
            labels: vec![],
            color: NoteColor::Default,
            pinned: false,
            archived: false,
            deleted: false,
            solution: String::new(),
            source: Source::User,
            review_pending: false,
            created_at: ts(day),
            updated_at: ts(day),
        }
    }

    fn project(id: &str, removed: bool) -> Project {
        Project {
            id: id.into(),
            name: id.into(),
            spreadsheet_id: String::new(),
            role: Role::Owner,
            order: 0,
            added_at: ts(1),
            removed,
            shared: false,
        }
    }

    fn ids(notes: &[Note], indices: &[usize]) -> Vec<String> {
        indices.iter().map(|&i| notes[i].id.clone()).collect()
    }

    fn select(notes: &[Note], projects: &[Project], scope: Scope, filters: Filters) -> Vec<String> {
        let query = Query::new(&filters.query);
        let picked = select_notes(notes, projects, &scope, &filters, |_, n| query.matches(n));
        ids(notes, &picked)
    }

    fn sample() -> (Vec<Note>, Vec<Project>) {
        let mut notes = vec![
            note("a", 1),
            note("b", 2),
            note("c", 3),
            note("d", 4),
            note("e", 5),
            note("f", 6),
            note("g", 7),
        ];
        notes[0].labels = vec!["Баг".into()];
        notes[0].status = Status::Done;
        notes[0].solution = "Утечка памяти в шейдере".into();
        notes[1].archived = true;
        notes[2].deleted = true;
        notes[3].project_id = Some("p1".into());
        notes[3].labels = vec!["Идея".into(), "идея".into()];
        notes[4].project_id = Some("gone".into());
        notes[5].review_pending = true;
        notes[6].pinned = true;
        (notes, vec![project("p1", false), project("gone", true)])
    }

    #[test]
    fn scopes() {
        let (notes, projects) = sample();
        let f = Filters::default();
        assert_eq!(
            select(&notes, &projects, Scope::All, f.clone()),
            ["g", "d", "a"]
        );
        assert_eq!(select(&notes, &projects, Scope::Inbox, f.clone()), ["g"]);
        assert_eq!(select(&notes, &projects, Scope::Archive, f.clone()), ["b"]);
        assert_eq!(select(&notes, &projects, Scope::Review, f.clone()), ["f"]);
        assert_eq!(
            select(&notes, &projects, Scope::Project("p1".into()), f.clone()),
            ["d"]
        );
        assert_eq!(select(&notes, &projects, Scope::NoProject, f), ["g", "a"]);
    }

    #[test]
    fn pinned_first_then_newest_created() {
        let (mut notes, projects) = sample();
        notes[0].updated_at = ts(30);
        assert_eq!(
            select(&notes, &projects, Scope::All, Filters::default()),
            ["g", "d", "a"]
        );
    }

    #[test]
    fn filters_and_search() {
        let (notes, projects) = sample();
        let by_status = Filters {
            status: Some(Status::Done),
            ..Filters::default()
        };
        assert_eq!(select(&notes, &projects, Scope::All, by_status), ["a"]);
        let by_label = Filters {
            label: Some("ИДЕЯ".into()),
            ..Filters::default()
        };
        assert_eq!(select(&notes, &projects, Scope::All, by_label), ["d"]);
        let search_solution = Filters {
            query: "  УТЕЧКА ".into(),
            ..Filters::default()
        };
        assert_eq!(
            select(&notes, &projects, Scope::All, search_solution),
            ["a"]
        );
        let search_title = Filters {
            query: "заметка g".into(),
            ..Filters::default()
        };
        assert_eq!(select(&notes, &projects, Scope::All, search_title), ["g"]);
    }

    #[test]
    fn lowered_search_matches_plain_search() {
        let (notes, _) = sample();
        for text in ["утечка", "ЗАМЕТКА", "нет такого", ""] {
            let query = Query::new(text);
            for note in &notes {
                assert_eq!(
                    query.matches(note),
                    query.matches_lowered(&search_text(note))
                );
            }
        }
    }

    #[test]
    fn counters() {
        let (notes, projects) = sample();
        let counts = count_notes(&notes, &projects, &Scope::All);
        assert_eq!(
            (counts.all, counts.inbox, counts.archive, counts.review),
            (3, 1, 1, 1)
        );
        assert_eq!(counts.project("p1"), 1);
        assert_eq!(counts.project("gone"), 0);
        assert_eq!(counts.no_project, 2);
        assert_eq!(counts.status(Status::New), 2);
        assert_eq!(counts.status(Status::Done), 1);
        assert_eq!(counts.label("идея"), 1, "duplicates on one note count once");
        assert_eq!(counts.label("Баг"), 1);

        let archive = count_notes(&notes, &projects, &Scope::Archive);
        assert_eq!(archive.statuses, [1, 0, 0]);
        assert_eq!(archive.label("Баг"), 0);
    }
}
