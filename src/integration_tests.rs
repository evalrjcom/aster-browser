//! Loopback-only HTTP integration tests; no external services required.
use crate::{forms, network};
use std::{io::{Read,Write},net::TcpListener,thread,time::Duration};

fn server() -> (String,thread::JoinHandle<String>) {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let url=format!("http://{}/",listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let worker=thread::spawn(move || {
        let deadline=std::time::Instant::now()+Duration::from_secs(8);
        let mut stream=loop {
            match listener.accept() {
                Ok((stream,_))=>break stream,
                Err(e) if e.kind()==std::io::ErrorKind::WouldBlock&&std::time::Instant::now()<deadline=>thread::sleep(Duration::from_millis(10)),
                Err(e)=>panic!("HTTP fixture: {e}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut bytes=Vec::new();
        let mut buffer=[0u8;4096];
        loop {
            let count=stream.read(&mut buffer).unwrap();
            if count==0 {break;}
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(i)=bytes.windows(4).position(|w|w==b"\r\n\r\n"){
                let head=String::from_utf8_lossy(&bytes[..i]);
                let n=head.lines().find_map(|l|l.split_once(':').filter(|(k,_)|k.eq_ignore_ascii_case("content-length")).and_then(|(_,v)|v.trim().parse::<usize>().ok())).unwrap_or(0);
                if bytes.len()>=i+4+n {break;}
            }
            assert!(bytes.len()<65536);
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>OK</p>").unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    (url,worker)
}
#[test]
fn submits_get_to_loopback() {
    let (url,worker)=server();
    let form=forms::parse("<form action='/search?old=1'><input name=q value='rust & fltk'></form>",&url).remove(0);
    let client=network::create_client().unwrap();
    let (_,html,_,is_html)=forms::submit(&client,&form,None).unwrap();
    assert!(html.contains("OK"));assert!(is_html);
    let req=worker.join().unwrap();
    assert!(req.starts_with("GET /search?q=rust+%26+fltk HTTP/1.1"));
    assert!(!req.contains("old=1"));
}
#[test]
fn submits_post_to_loopback() {
    let (url,worker)=server();
    let form=forms::parse("<form method=post><input name=q value='rust & fltk'><input type=hidden name=mode value=lite></form>",&url).remove(0);
    let client=network::create_client().unwrap();
    forms::submit(&client,&form,None).unwrap();
    let req=worker.join().unwrap();
    assert!(req.starts_with("POST / HTTP/1.1"));
    assert!(req.contains("q=rust+%26+fltk&mode=lite"));
}
