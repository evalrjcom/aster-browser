#![no_main]

use aster_browser::{
    cancel::Cancellation, document::parse_bounded_document, render::render_document,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let html = String::from_utf8_lossy(data);
    if let Ok(document) = parse_bounded_document(&html, Cancellation::never()) {
        let (text, _, links) = render_document(&document, "https://example.org/path/");
        let mut previous_end = 0;
        for link in links {
            assert!(link.bytes.start >= previous_end);
            assert!(link.bytes.start < link.bytes.end);
            assert!(text.get(link.bytes.clone()).is_some());
            previous_end = link.bytes.end;
        }
    }
});
