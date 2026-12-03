//! Runs `apps-script/Code.gs` in a JavaScript engine against an in-memory
//! fake of the Google services (`tests/gs/fake_google.js`). The scenarios in
//! `tests/gs/scenarios.js` cover what the program relies on; the real Google
//! behaviour is checked by hand (docs/SETUP_SHEETS.md).

mod common;

use common::{KEY, engine, eval_text, script_with_key};

const SCENARIOS: &str = include_str!("gs/scenarios.js");

const RUNNER: &str = r#"
function __run(name) {
  try {
    SCENARIOS[name]();
    return 'ok';
  } catch (err) {
    return 'FAIL: ' + (err && err.message ? err.message : String(err));
  }
}
"#;

fn scenario_engine(script: &str) -> boa_engine::Context {
    let scenarios = format!("var KEY = '{KEY}';\n{SCENARIOS}\n{RUNNER}");
    engine(script, &[&scenarios])
}

#[test]
fn code_gs_scenarios() {
    let script = script_with_key();
    let names = eval_text(
        &mut scenario_engine(&script),
        "Object.keys(SCENARIOS).join(',')",
    );
    let names: Vec<&str> = names.split(',').collect();
    assert!(names.len() >= 10, "{names:?}");
    let failures: Vec<String> = names
        .iter()
        .filter_map(|name| {
            // Each scenario gets a clean engine: fresh spreadsheets and properties.
            let result = eval_text(&mut scenario_engine(&script), &format!("__run('{name}')"));
            (result != "ok").then(|| format!("{name}: {result}"))
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn script_without_a_key_refuses_everything() {
    let mut context = scenario_engine(devnotes_sheets::SCRIPT);
    let code = eval_text(
        &mut context,
        "__active = __book('x'); JSON.parse(doPost({ postData: { contents: JSON.stringify({ action: 'ping', key: 'ЗАМЕНИТЕ_НА_СВОЙ_КЛЮЧ' }) } }).getContent()).code",
    );
    assert_eq!(code, "no_secret");
}

#[test]
fn script_copied_with_a_generated_key_answers_only_that_key() {
    let key = devnotes_sheets::generate_key().expect("random");
    let mut context = scenario_engine(&devnotes_sheets::script_with_key(&key));
    eval_text(&mut context, "__active = __book('x'); 'ready'");
    let mut ping = |key: &str| {
        let request = format!(
            "{{ postData: {{ contents: JSON.stringify({{ action: 'ping', key: '{key}' }}) }} }}"
        );
        eval_text(
            &mut context,
            &format!(
                "(function () {{ const r = JSON.parse(doPost({request}).getContent()); return r.ok ? 'ok' : r.code; }})()"
            ),
        )
    };
    assert_eq!(ping(&key), "ok");
    assert_eq!(ping("other-key"), "bad_key");
}

#[test]
fn script_version_matches_the_program() {
    let line = format!("const VERSION = {};", devnotes_sheets::SCRIPT_VERSION);
    assert!(devnotes_sheets::SCRIPT.contains(&line), "{line}");
}
