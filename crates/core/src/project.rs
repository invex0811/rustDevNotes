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
    }
}

/// Projects shown in the app, in the user's order.
pub fn active_projects(projects: &[Project]) -> Vec<&Project> {
    let mut active: Vec<&Project> = projects.iter().filter(|p| !p.removed).collect();
    active.sort_by(|a, b| a.order.cmp(&b.order).then(a.added_at.cmp(&b.added_at)));
    active
}

/// Shared projects are marked with an icon.
pub fn is_shared(project: &Project) -> bool {
    project.role == Role::Member
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(iso: &str) -> Timestamp {
        Timestamp::parse(iso).expect("valid")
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
