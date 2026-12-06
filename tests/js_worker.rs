//! Exercise the real binary's process boundary, not only an in-process test runtime.
use std::{
    io::Write,
    process::{Command, Stdio},
};
#[test]
fn quickjs_worker_protocol() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aster-browser"))
        .arg("--js-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let input = serde_json::json!({
        "tree":{"tag":"body","attrs":{},"children":[{"tag":"p","attrs":{"id":"msg"},"children":["Old"]}]},
        "title":"Original","scripts":["document.addEventListener('DOMContentLoaded',()=>{document.getElementById('msg').textContent='New';document.title='Changed';});"]
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let result: Result<Option<(String, String)>, String> =
        serde_json::from_slice(&output.stdout).unwrap();
    let (title, text) = result.unwrap().unwrap();
    assert_eq!(title, "Changed");
    assert!(text.contains("New"));
}
