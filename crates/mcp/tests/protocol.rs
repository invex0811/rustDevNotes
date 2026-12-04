//! The server as an MCP client sees it: JSON-RPC lines over a byte stream,
//! the same as stdio.

use devnotes_mcp::{INSTRUCTIONS, serve};
use devnotes_store::{LOCAL_DB_FILE, Store};
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

struct Client {
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
    write: WriteHalf<DuplexStream>,
    next_id: u64,
}

impl Client {
    async fn send(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.write.write_all(line.as_bytes()).await.expect("write");
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        loop {
            let line = self.lines.next_line().await.expect("read").expect("line");
            let message: Value = serde_json::from_str(&line).expect("json");
            if message["id"] == id {
                return message;
            }
        }
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> (bool, Value) {
        let response = self
            .request(
                "tools/call",
                json!({ "name": tool, "arguments": arguments }),
            )
            .await;
        let result = &response["result"];
        let text = result["content"][0]["text"].as_str().expect("text");
        let is_error = result["isError"].as_bool().unwrap_or(false);
        (is_error, serde_json::from_str(text).expect("tool json"))
    }
}

async fn connect(store: Store) -> (Client, tokio::task::JoinHandle<()>) {
    let (client_side, server_side) = tokio::io::duplex(64 * 1024);
    let (server_read, server_write) = tokio::io::split(server_side);
    let server = tokio::spawn(async move {
        serve(store, server_read, server_write)
            .await
            .expect("serve");
    });
    let (read, write) = tokio::io::split(client_side);
    let mut client = Client {
        lines: BufReader::new(read).lines(),
        write,
        next_id: 0,
    };
    let init = client
        .request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }),
        )
        .await;
    assert_eq!(init["result"]["serverInfo"]["name"], "devnotes");
    assert_eq!(init["result"]["instructions"], INSTRUCTIONS);
    client
        .send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await;
    (client, server)
}

#[tokio::test]
async fn claude_code_creates_a_card_the_window_sees() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join(LOCAL_DB_FILE);
    let window = Store::open(&path).expect("window");
    let version = window.data_version().expect("version");
    let (mut client, server) = connect(Store::open(&path).expect("mcp")).await;

    let listed = client.request("tools/list", json!({})).await;
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let mut names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("name"))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "create_notes",
            "get_note",
            "list_notes",
            "list_projects",
            "update_note"
        ]
    );
    let create = tools
        .iter()
        .find(|t| t["name"] == "create_notes")
        .expect("create_notes");
    assert!(
        create["description"]
            .as_str()
            .expect("description")
            .contains("На проверку")
    );
    assert_eq!(
        create["inputSchema"]["required"],
        json!(["projectId", "notes"])
    );
    assert_eq!(create["annotations"]["readOnlyHint"], false);
    let list = tools
        .iter()
        .find(|t| t["name"] == "list_notes")
        .expect("list_notes");
    assert_eq!(list["annotations"]["readOnlyHint"], true);

    let (is_error, projects) = client.call("list_projects", json!({})).await;
    assert!(!is_error);
    assert_eq!(projects["projects"][0]["id"], "none");

    let (is_error, created) = client
        .call(
            "create_notes",
            json!({
                "projectId": "none",
                "notes": [{ "title": "Звук пропадает после паузы", "labels": ["Баг"] }]
            }),
        )
        .await;
    assert!(!is_error, "{created}");
    let id = created["created"][0]["id"].as_str().expect("id").to_owned();

    assert_ne!(window.data_version().expect("version"), version);
    let note = window.load_note(&id).expect("load").expect("note");
    assert!(note.review_pending);
    assert_eq!(note.source.as_str(), "ai_mcp");

    let (is_error, answer) = client
        .call("update_note", json!({ "noteId": id, "status": "wip" }))
        .await;
    assert!(!is_error, "{answer}");
    assert_eq!(answer["note"]["status"], "wip");

    let (is_error, answer) = client
        .call(
            "create_notes",
            json!({ "projectId": "nope", "notes": [{ "title": "A" }] }),
        )
        .await;
    assert!(is_error);
    assert!(
        answer["error"]
            .as_str()
            .expect("error")
            .contains("list_projects")
    );

    drop(client);
    server.await.expect("server stops when the client leaves");
}
