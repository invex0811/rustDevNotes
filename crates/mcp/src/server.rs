//! The MCP side: tool descriptions for the AI and the conversion of answers
//! into tool results. Errors are results with `isError` and a JSON
//! `{ "error": … }` text, so the AI reads them and can fix its request.

use std::sync::{Arc, Mutex, PoisonError};

use devnotes_store::Store;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde_json::{Value, json};

use crate::tools::{
    CreateNotesParams, GetNoteParams, ListNotesParams, ToolError, Tools, UpdateNoteParams,
};

pub const INSTRUCTIONS: &str = "DevNotes keeps the user's ideas, bugs and fixes per project in \
the DevNotes desktop app on this computer; this server reads and writes the app's local \
database. Use list_projects, then list_notes / get_note to read. create_notes puts new cards \
into the user's review queue (\"На проверку\") in the app, never straight into their notes. \
There are no tools to delete or archive notes.";

const LIST_PROJECTS: &str = "Lists the projects in the user's DevNotes (a notes app for game \
and software developers; the data lives in the DevNotes desktop app on this computer). Call this \
first to get the project id needed by list_notes and create_notes. Returns id, name and role \
(owner, or member of a project shared by someone else). The entry with id \"none\" \
(\"Без проекта\") holds notes that belong to no project.";

const LIST_NOTES: &str = "Lists notes (ideas, bugs, fixes) of one DevNotes project, newest \
first (pinned ones on top), without archived or deleted ones. Each note has id, title, status \
(new, wip = in progress, done), labels (for example \"Баг\" = bug, \"Идея\" = idea, \"Фикс\" = \
fix), a short excerpt of the text, whether a solution is recorded, and whether it still waits \
for the user's review. Optional filters: status, label (case-insensitive), query (searches \
title, text and solution), limit (default 50, at most 200; \"total\" tells how many matched). \
Use get_note to read a note in full. Check existing notes before creating new ones to avoid \
duplicates.";

const GET_NOTE: &str = "Returns one DevNotes note in full: title, text, status, labels, the \
solution (\"how I fixed it\"), project id and timestamps. Pass projectId when you know it; \
without it every project is searched.";

const CREATE_NOTES: &str = "Creates up to 50 note cards in a DevNotes project, for example bugs \
found in the code or ideas. The cards do NOT appear among the user's notes right away: they \
always go to \"На проверку\" (review) in the DevNotes app, where the user accepts or deletes \
them. Tell the user this after creating cards. Only \"title\" is required (up to 200 \
characters). \"body\" is plain text without Markdown; for a bug write three lines: \
\"Что случилось: …\", \"Как повторить: …\", \"Ожидалось: …\" (what happened, how to reproduce, \
what was expected). Write titles and text in the language the user writes in. \"labels\" are \
label names: \"Баг\" for a bug, \"Идея\" for an idea, \"Фикс\" for a fix, or the user's own; \
labels that do not exist yet are created, at most 10 per call. \"status\" is new (default), \
wip or done. \"solution\" describes how a bug was fixed. Call list_notes first to avoid \
duplicates.";

const UPDATE_NOTE: &str = "Changes the status, the labels or the solution (\"how I fixed it\") \
of an existing DevNotes note, for example to mark a bug as done after fixing it. The title and \
the text are never changed by this tool. Pass at least one of status, labels, solution. \
\"labels\" replaces the whole list of labels; labels that do not exist yet are created, at \
most 10 per call. A non-empty solution also adds the \"Фикс\" label. Pass projectId when you \
know it; without it every project is searched.";

/// One server per connection. The store sits behind a mutex because tool
/// calls may run concurrently; each call is a short read or one write
/// transaction.
#[derive(Clone)]
pub struct DevNotesServer {
    tools: Arc<Mutex<Tools>>,
    tool_router: ToolRouter<Self>,
}

impl DevNotesServer {
    fn run(
        &self,
        name: &str,
        call: impl FnOnce(&mut Tools) -> Result<Value, ToolError>,
    ) -> CallToolResult {
        let mut tools = self.tools.lock().unwrap_or_else(PoisonError::into_inner);
        match call(&mut tools) {
            Ok(answer) => CallToolResult::success(vec![ContentBlock::text(pretty(&answer))]),
            Err(err) => {
                match &err {
                    ToolError::User(message) => tracing::info!(tool = name, "refused: {message}"),
                    ToolError::Store(store) => tracing::error!(tool = name, "{store}"),
                }
                let text = pretty(&json!({ "error": err.to_string() }));
                CallToolResult::error(vec![ContentBlock::text(text)])
            }
        }
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

#[tool_router]
impl DevNotesServer {
    pub fn new(store: Store) -> Self {
        Self {
            tools: Arc::new(Mutex::new(Tools::new(store))),
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = LIST_PROJECTS,
        annotations(title = "List DevNotes projects", read_only_hint = true, open_world_hint = false)
    )]
    fn list_projects(&self) -> CallToolResult {
        self.run("list_projects", |tools| tools.list_projects())
    }

    #[tool(
        description = LIST_NOTES,
        annotations(title = "List notes of a project", read_only_hint = true, open_world_hint = false)
    )]
    fn list_notes(&self, Parameters(params): Parameters<ListNotesParams>) -> CallToolResult {
        self.run("list_notes", |tools| tools.list_notes(params))
    }

    #[tool(
        description = GET_NOTE,
        annotations(title = "Read a note", read_only_hint = true, open_world_hint = false)
    )]
    fn get_note(&self, Parameters(params): Parameters<GetNoteParams>) -> CallToolResult {
        self.run("get_note", |tools| tools.get_note(params))
    }

    #[tool(
        description = CREATE_NOTES,
        annotations(
            title = "Create note cards for review",
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    fn create_notes(&self, Parameters(params): Parameters<CreateNotesParams>) -> CallToolResult {
        self.run("create_notes", |tools| tools.create_notes(params))
    }

    #[tool(
        description = UPDATE_NOTE,
        annotations(
            title = "Update status, labels or solution",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn update_note(&self, Parameters(params): Parameters<UpdateNoteParams>) -> CallToolResult {
        self.run("update_note", |tools| tools.update_note(params))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for DevNotesServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("devnotes", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}
