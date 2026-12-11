#![no_main]

use aster_browser::{cancel::Cancellation, document::parse_bounded_document, forms};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let input = String::from_utf8_lossy(data);
    let html = format!("<form id=fixture>{input}<textarea name=body>sample</textarea></form>");
    let Ok(document) = parse_bounded_document(&html, Cancellation::never()) else {
        return;
    };
    for form in forms::parse_document(&document, "https://example.org/") {
        let submitter = form
            .controls
            .iter()
            .position(|control| control.kind == "submit");
        let _ = forms::validate(&form, submitter);
        if let Ok(fields) = forms::wire_fields(&form, submitter) {
            for (name, value) in fields {
                assert!(!name.is_empty());
                for field in [name, value] {
                    let remaining = field.replace("\r\n", "");
                    assert!(!remaining.contains(['\r', '\n']));
                }
            }
        }
    }
});
