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
    let result: Result<Option<(String, Option<String>)>, String> =
        serde_json::from_slice(&output.stdout).unwrap();
    let (title, text) = result.unwrap().unwrap();
    assert_eq!(title, "Changed");
    assert!(text.unwrap().contains("New"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "../src/worker_sandbox.rs"]
mod worker_sandbox;

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn linux_worker_sandbox_restricts_files_and_network() {
    const PROBE: &str = "ASTER_TEST_SANDBOX_PROBE";
    if std::env::var_os(PROBE).is_some() {
        // The filter survives for the life of this disposable probe process.
        worker_sandbox::enter().unwrap();
        let file = std::fs::File::open("/dev/null").unwrap_err();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap_err();
        assert_eq!(file.raw_os_error(), Some(libc::EPERM));
        assert_eq!(socket.raw_os_error(), Some(libc::EPERM));
        std::process::exit(0);
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "linux_worker_sandbox_restricts_files_and_network",
            "--nocapture",
        ])
        .env(PROBE, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}
