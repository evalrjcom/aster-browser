//! Loopback-only HTTP integration tests; no external services required.
use crate::{forms, network};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

fn server() -> (String, thread::JoinHandle<String>) {
    server_with_response(b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>OK</p>")
}

fn server_with_response(response: &'static [u8]) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("HTTP fixture: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let count = stream.read(&mut buffer).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..i]);
                let n = head
                    .lines()
                    .find_map(|l| {
                        l.split_once(':')
                            .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if bytes.len() >= i + 4 + n {
                    break;
                }
            }
            assert!(bytes.len() < 65536);
        }
        stream.write_all(response).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    (url, worker)
}
#[test]
fn submits_get_to_loopback() {
    let (url, worker) = server();
    let form = forms::parse(
        "<form action='/search?old=1'><input name=q value='rust & fltk'></form>",
        &url,
    )
    .remove(0);
    let client = network::create_client().unwrap();
    let (_, html, _, is_html) = forms::submit(&client, &form, None).unwrap();
    assert!(html.contains("OK"));
    assert!(is_html);
    let req = worker.join().unwrap();
    assert!(req.starts_with("GET /search?q=rust+%26+fltk HTTP/1.1"));
    assert!(!req.contains("old=1"));
}
#[test]
fn submits_post_to_loopback() {
    let (url, worker) = server();
    let form=forms::parse("<form method=post><input name=q value='rust & fltk'><input type=hidden name=mode value=lite></form>",&url).remove(0);
    let client = network::create_client().unwrap();
    forms::submit(&client, &form, None).unwrap();
    let req = worker.join().unwrap();
    assert!(req.starts_with("POST / HTTP/1.1"));
    assert!(req.contains("q=rust+%26+fltk&mode=lite"));
}

#[test]
fn textarea_line_endings_are_serialized_as_crlf() {
    let (url, worker) = server();
    let mut form = forms::parse(
        "<form method=post><textarea name=q></textarea></form>",
        &url,
    )
    .remove(0);
    form.controls[0].value = "one\ntwo\rthree\r\nfour".into();
    forms::submit(&network::create_client().unwrap(), &form, None).unwrap();
    let request = worker.join().unwrap();
    assert!(request.ends_with("q=one%0D%0Atwo%0D%0Athree%0D%0Afour"));
}

#[test]
fn navigation_cookie_is_shared_with_explicit_requests() {
    use std::sync::{atomic::AtomicU64, Arc};
    let (origin, first) = server_with_response(b"HTTP/1.1 200 OK\r\nSet-Cookie: aster=session; Path=/\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>OK</p>");
    let jar = Arc::new(crate::cookies::SessionCookies::default());
    let (blocking, client) = network::create_clients(jar.clone()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    network::navigate(
        &runtime,
        &client,
        url::Url::parse(&origin).unwrap(),
        &AtomicU64::new(1),
        1,
    )
    .unwrap();
    first.join().unwrap();
    assert!(!jar.allows_cache());

    let (origin, second) = server();
    let form = forms::parse("<form><input name=q value=test></form>", &origin).remove(0);
    forms::submit(&blocking, &form, None).unwrap();
    assert!(second
        .join()
        .unwrap()
        .to_ascii_lowercase()
        .contains("\r\ncookie: aster=session\r\n"));
}

// A loopback fixture holds a request open until the navigation generation changes.
#[test]
fn active_get_is_cancelled() {
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    listener.set_nonblocking(true).unwrap();
    let generation = Arc::new(AtomicU64::new(1));
    let worker_generation = generation.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("cancel fixture: {e}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = [0u8; 1024];
        assert!(socket.read(&mut request).unwrap() > 0);
        worker_generation.store(2, Ordering::SeqCst);
        // Keep the HTTP server waiting; cancellation must not need a response.
        let _ = done_rx.recv_timeout(Duration::from_secs(5));
    });
    let (_blocking, client) = network::create_clients(Default::default()).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = network::navigate(&runtime, &client, url, &generation, 1);
    let _ = done_tx.send(());
    server.join().unwrap();
    assert!(matches!(result,Err(message) if message=="Navigation cancelled"));
}
#[test]
fn malformed_html_and_entity_conformance_subset() {
    let (text,_)=crate::render::render("<!doctype html><p>first<p>Second &amp; third<ul><li>A<li>B</ul><script>not visible</script>");
    assert!(text.contains("first"));
    assert!(text.contains("Second & third"));
    assert!(text.contains("• A"));
    assert!(text.contains("• B"));
    assert!(!text.contains("not visible"));
    let form=forms::parse("<form><input name='x' disabled><input name='a' value='&amp;'><input type=checkbox checked name='ok'></form>","https://example.org/").remove(0);
    assert_eq!(
        forms::pairs(&form, None),
        vec![("a".into(), "&".into()), ("ok".into(), "on".into())]
    );
}
