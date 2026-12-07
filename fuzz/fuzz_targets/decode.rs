#![no_main]

use aster_browser::network::decode_bytes;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (header, body) = match data.iter().take(128).position(|&byte| byte == b'\n') {
        Some(at) => (&data[..at], &data[at + 1..]),
        None => (&[][..], data),
    };
    let mime = std::str::from_utf8(header)
        .ok()
        .and_then(|header| header.parse::<mime::Mime>().ok());
    if let Ok(decoded) = decode_bytes(body, mime.as_ref()) {
        assert!(decoded.len() <= 8 * 1024 * 1024);
        assert!(!decoded.contains('\0'));
    }
});
