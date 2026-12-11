#![no_main]

use aster_browser::{cancel::Cancellation, css, document::parse_bounded_document, render};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let source = String::from_utf8_lossy(data);
    let _ = css::inline_declarations(&source);
    let _ = css::rules(&source, 128);
    let html =
        format!("<style>{source}</style><main id=main><p data-test>hello</p><p>world</p></main>");
    if let Ok(document) = parse_bounded_document(&html, Cancellation::never()) {
        let (_, appearance, _) = render::render_document(&document, "https://example.org/");
        assert!(appearance.size.is_none_or(|size| (10..=28).contains(&size)));
    }
});
