use crate::{cancel::Cancellation, network};
use html5ever::tendril::TendrilSink;
use scraper::{Html, HtmlTreeSink, Selector};
use url::Url;

pub fn parse_bounded_document(html: &str, cancel: Cancellation<'_>) -> Result<Html, &'static str> {
    const MARKUP_LIMIT: usize = 50_000;
    const CHUNK_BYTES: usize = 8192;
    let mut markup = 0;
    for chunk in html.as_bytes().chunks(CHUNK_BYTES) {
        cancel.check().map_err(|_| "Navigation cancelled")?;
        markup += chunk.iter().filter(|&&byte| byte == b'<').count();
        if markup > MARKUP_LIMIT {
            return Err("HTML exceeds the document markup budget");
        }
    }

    // Keep the HTML5 tokenizer's state across chunks so entities, elements, and
    // Unicode still parse identically while Stop can run between segments.
    let mut parser =
        html5ever::parse_document(HtmlTreeSink::new(Html::new_document()), Default::default());
    let mut start = 0;
    while start < html.len() {
        cancel.check().map_err(|_| "Navigation cancelled")?;
        let mut end = (start + CHUNK_BYTES).min(html.len());
        while !html.is_char_boundary(end) {
            end -= 1;
        }
        parser.process(html[start..end].into());
        start = end;
    }
    cancel.check().map_err(|_| "Navigation cancelled")?;
    let document = parser.finish();
    cancel.check().map_err(|_| "Navigation cancelled")?;
    Ok(document)
}

pub(crate) fn document_base(doc: &Html, url: &str) -> Option<Url> {
    let url = Url::parse(url).ok().filter(network::safe_url)?;
    let base = doc
        .select(&Selector::parse("base[href]").unwrap())
        .next()
        .and_then(|element| {
            let href = element.value().attr("href")?;
            // One oversized base would otherwise be copied into every form and link.
            (href.len() <= 8192).then(|| url.join(href).ok()).flatten()
        })
        .filter(|base| base.as_str().len() <= 8192 && network::safe_url(base));
    Some(base.unwrap_or(url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn chunked_parse_preserves_unicode_and_entities() {
        let html = format!("<p>{}é&amp;雪</p>", "a".repeat(8188));
        let doc = parse_bounded_document(&html, Cancellation::never()).unwrap();
        assert_eq!(doc.html(), Html::parse_document(&html).html());
    }

    #[test]
    fn tokenizer_stops_between_chunks_after_the_markup_scan() {
        let html = "<p>small</p>".repeat(2048);
        let preflight = html.len().div_ceil(8192);
        let checks = Cell::new(0);
        let stop = || {
            checks.set(checks.get() + 1);
            checks.get() > preflight + 1
        };
        assert_eq!(
            parse_bounded_document(&html, Cancellation::new(&stop)).unwrap_err(),
            "Navigation cancelled"
        );
        assert_eq!(checks.get(), preflight + 2);
    }
}
