use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;

use super::*;

const V: u32 = crate::SCRIPT_VERSION;

/// One request as the fake server saw it.
#[derive(Debug)]
struct Seen {
    method: String,
    path: String,
    body: String,
}

/// Answers each connection with the next response in `responses`, then
/// closes it. Returns the base URL and the requests it saw.
fn serve(responses: Vec<String>) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for response in responses {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("request line");
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).expect("header");
                if header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let _ = sender.send(Seen {
                method,
                path,
                body: String::from_utf8_lossy(&body).into_owned(),
            });
            let mut stream = stream;
            stream.write_all(response.as_bytes()).expect("write");
        }
    });
    (base, receiver)
}

fn response(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn redirect_to(location: &str) -> String {
    response(
        "302 Moved Temporarily",
        &format!("Location: {location}\r\n"),
        "",
    )
}

fn json_ok(data: &str) -> String {
    response(
        "200 OK",
        "Content-Type: application/json\r\n",
        &format!(r#"{{"ok":true,"data":{data},"version":{V}}}"#),
    )
}

#[tokio::test]
async fn post_follows_the_redirect_with_a_get() {
    let (base, seen) = serve(vec![
        redirect_to("/macros/echo?user_content_key=abc"),
        json_ok(r#"{"spreadsheet_id":"sheet-1"}"#),
    ]);
    let client = Client::new(&format!("{base}/macros/s/x/exec"), "секрет").expect("client");
    let data = client.call("ping", json!({})).await.expect("ping");
    assert_eq!(data["spreadsheet_id"], "sheet-1");

    let post = seen.recv().expect("post");
    assert_eq!(post.method, "POST");
    assert_eq!(post.path, "/macros/s/x/exec");
    let body: Value = serde_json::from_str(&post.body).expect("json body");
    assert_eq!(body, json!({ "action": "ping", "key": "секрет" }));

    let get = seen.recv().expect("get");
    assert_eq!(get.method, "GET");
    assert_eq!(get.path, "/macros/echo?user_content_key=abc");
    assert_eq!(get.body, "");
}

#[tokio::test]
async fn status_codes_become_errors() {
    for (status, expected) in [
        ("429 Too Many Requests", SyncError::Unavailable(429)),
        ("503 Service Unavailable", SyncError::Unavailable(503)),
    ] {
        let (base, _seen) = serve(vec![response(status, "", "")]);
        let client = Client::new(&base, "k").expect("client");
        let err = client.call("pull", json!({})).await.expect_err("error");
        assert_eq!(err, expected);
        assert!(err.is_temporary());
    }
    let (base, _seen) = serve(vec![response("403 Forbidden", "", "<html>no</html>")]);
    let err = Client::new(&base, "k")
        .unwrap()
        .call("pull", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(err, SyncError::Access(_)), "{err:?}");
    assert!(!err.is_temporary());
}

#[tokio::test]
async fn no_server_is_offline() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let err = Client::new(&base, "k")
        .unwrap()
        .call("ping", json!({}))
        .await
        .unwrap_err();
    assert!(err.is_offline(), "{err:?}");
    assert!(err.is_temporary());
}

#[tokio::test]
async fn sign_in_page_asks_for_access_for_everyone() {
    let page = "<!DOCTYPE html><html><a href=\"https://accounts.google.com/ServiceLogin\">Sign in</a></html>";
    let (base, _seen) = serve(vec![response(
        "200 OK",
        "Content-Type: text/html\r\n",
        page,
    )]);
    let err = Client::new(&base, "k")
        .unwrap()
        .call("ping", json!({}))
        .await
        .unwrap_err();
    assert!(err.user_message().contains("Доступ: все"), "{err:?}");
}

#[test]
fn script_answers_are_read() {
    assert_eq!(
        parse_response(&format!(r#"{{"ok":true,"data":{{"a":1}},"version":{V}}}"#)),
        Ok(json!({ "a": 1 }))
    );
    assert_eq!(
        parse_response(&format!(
            r#"{{"ok":false,"code":"bad_key","error":"Неверный секретный ключ","version":{V}}}"#
        )),
        Err(SyncError::Script {
            code: "bad_key".into(),
            message: "Неверный секретный ключ".into()
        })
    );
    let busy = parse_response(&format!(
        r#"{{"ok":false,"code":"busy","error":"занято","version":{V}}}"#
    ));
    assert!(busy.unwrap_err().is_temporary());
}

#[test]
fn old_or_foreign_scripts_are_recognised() {
    // A newer program, an older script.
    assert_eq!(
        parse_response(r#"{"ok":true,"data":{}}"#),
        Err(SyncError::OldScript { found: 0 })
    );
    assert_eq!(
        parse_response(r#"{"ok":false,"error":"Неизвестное действие: pull"}"#),
        Err(SyncError::OldScript { found: 0 })
    );
    // A wrong key is a wrong key, whatever the version.
    assert!(matches!(
        parse_response(r#"{"ok":false,"error":"Неверный секретный ключ","code":"bad_key"}"#),
        Err(SyncError::Script { .. })
    ));
    // Some other JSON service.
    assert!(matches!(
        parse_response(r#"{"status":"fine"}"#),
        Err(SyncError::BadResponse(_))
    ));
    assert!(matches!(
        parse_response("plain text"),
        Err(SyncError::BadResponse(_))
    ));
}

#[test]
fn web_app_addresses_are_checked() {
    let good = "https://script.google.com/macros/s/AKfycbx123/exec";
    assert_eq!(validate_url(&format!("  {good} \n")), Ok(good.to_owned()));
    assert!(validate_url("https://script.google.com/a/macros/example.com/s/AKfy/exec").is_ok());
    for bad in [
        "",
        "http://script.google.com/macros/s/x/exec",
        "https://script.google.com/macros/s/x/dev",
        "https://script.google.com/home/projects/x/edit",
        "https://docs.google.com/spreadsheets/d/x/edit",
        "https://script.google.com/macros/s/x/exec?foo=1",
    ] {
        assert!(validate_url(bad).is_err(), "{bad}");
    }
}

#[test]
fn request_body_carries_action_and_key() {
    let body: Value =
        serde_json::from_str(&request_body("pull", "k", json!({ "since": "x" }))).unwrap();
    assert_eq!(body, json!({ "action": "pull", "key": "k", "since": "x" }));
}
