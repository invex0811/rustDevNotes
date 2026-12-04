//! Shared projects: giving someone edit access to a project spreadsheet
//! ("Поделиться") and adding someone else's project ("Подключить общий
//! проект"). Both go through the user's own script.

use devnotes_core::Project;
use devnotes_core::share::spreadsheet_link;
use devnotes_core::sheet_rows::row_to_project;
use devnotes_store::Store;
use serde_json::json;

use crate::client::{Api, SyncError};
use crate::sync::{Error, object, text};

/// Gives `email` edit access to the project's spreadsheet and marks the
/// project shared. Returns the link to send to that person.
pub async fn share_project<A: Api>(
    api: &A,
    store: &Store,
    project_id: &str,
    email: &str,
) -> Result<String, Error> {
    let data = api
        .call(
            "share_project",
            json!({ "project_id": project_id, "email": email.trim() }),
        )
        .await?;
    let spreadsheet_id = text(&data, "spreadsheet_id");
    if let Some(mut project) = store
        .load_projects()?
        .into_iter()
        .find(|p| p.id == project_id)
        && !project.shared
    {
        project.shared = true;
        store.apply_project(&project)?;
    }
    let url = text(&data, "url");
    Ok(if url.is_empty() {
        spreadsheet_link(&spreadsheet_id)
    } else {
        url
    })
}

/// Adds someone else's project spreadsheet to the user's projects. Its notes
/// arrive with the next pull.
pub async fn connect_project<A: Api>(api: &A, store: &Store, link: &str) -> Result<Project, Error> {
    let data = api
        .call("connect_project", json!({ "link": link.trim() }))
        .await?;
    let project = data
        .get("project")
        .and_then(object)
        .and_then(row_to_project)
        .ok_or_else(|| SyncError::BadResponse("нет проекта в ответе".to_owned()))?;
    store.apply_project(&project)?;
    Ok(project)
}
