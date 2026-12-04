//! Project rules.

use crate::limits::PROJECT_NAME_MAX_CHARS;
use crate::model::{Project, Role};
use crate::note::new_note_id;
use crate::timestamp::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectNameError {
    Empty,
    TooLong,
}

/// Returns the trimmed name if it is acceptable.
pub fn validate_project_name(name: &str) -> Result<String, ProjectNameError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(ProjectNameError::Empty);
    }
    if trimmed.chars().count() > PROJECT_NAME_MAX_CHARS {
        return Err(ProjectNameError::TooLong);
    }
    Ok(trimmed.to_owned())
}

/// A new project that lives only in the local database.
pub fn new_local_project(name: String, existing: &[Project], now: Timestamp) -> Project {
    let order = existing
        .iter()
        .map(|p| p.order)
        .max()
        .map_or(0, |max| max + 1);
    Project {
        id: new_note_id(),
        name,
        spreadsheet_id: String::new(),
        role: Role::Owner,
        order,
        added_at: now,
        removed: false,
        shared: false,
    }
}

/// Projects shown in the app, in the user's order.
pub fn active_projects(projects: &[Project]) -> Vec<&Project> {
    let mut active: Vec<&Project> = projects.iter().filter(|p| !p.removed).collect();
    active.sort_by(|a, b| a.order.cmp(&b.order).then(a.added_at.cmp(&b.added_at)));
    active
}

/// Other people can edit it: the user shared it ("Поделиться") or joined
/// someone else's ("Подключить общий проект"). Marked with an icon.
pub fn is_shared(project: &Project) -> bool {
    project.shared || project.role == Role::Member
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(iso: &str) -> Timestamp {
        Timestamp::parse(iso).expect("valid")
    }

    #[test]
    fn shared_means_shared_by_the_owner_or_joined() {
        let mut project = new_local_project("Игра".into(), &[], ts("2026-12-03T10:00:00.000Z"));
        assert!(!is_shared(&project));
        project.shared = true;
        assert!(is_shared(&project));
        project.shared = false;
        project.role = Role::Member;
        assert!(is_shared(&project));
    }

    #[test]
    fn validates_names() {
        assert_eq!(validate_project_name("  "), Err(ProjectNameError::Empty));
        assert_eq!(
            validate_project_name(&"п".repeat(81)),
            Err(ProjectNameError::TooLong)
        );
        assert_eq!(
            validate_project_name(" Платформер "),
            Ok("Платформер".to_owned())
        );
    }

    #[test]
    fn new_projects_go_last_and_removed_are_hidden() {
        let now = ts("2026-12-03T10:00:00Z");
        let a = new_local_project("A".into(), &[], now);
        let mut b = new_local_project("B".into(), std::slice::from_ref(&a), now);
        assert_eq!((a.order, b.order), (0, 1));
        assert!(a.spreadsheet_id.is_empty());
        let c = new_local_project("C".into(), &[a.clone(), b.clone()], now);
        b.removed = true;
        let all = [c.clone(), b, a.clone()];
        let names: Vec<&str> = active_projects(&all)
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(names, ["A", "C"]);
    }
}
