//! Compact HTML and CSS rendering for the native text view.
use scraper::{ElementRef, Html, Selector};
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Appearance {
    pub foreground: Option<(u8, u8, u8)>,
    pub background: Option<(u8, u8, u8)>,
    pub size: Option<i32>,
}

// Supported selector subset: type, universal, ID, class, and simple combinators.
// Skip selectors with attributes, pseudo-classes, escapes, and nesting rather than
// assigning them incorrect specificity. Each comma-separated selector is ranked separately.
fn specificity(selector: &str) -> Option<(u32, u32, u32)> {
    if selector.is_empty()
        || !selector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.#* >+~\t\r\n".contains(&b))
    {
        return None;
    }
    let (mut ids, mut classes, mut types) = (0u32, 0u32, 0u32);
    let mut start = true;
    for b in selector.bytes() {
        match b {
            b'#' => {
                ids += 1;
                start = false;
            }
            b'.' => {
                classes += 1;
                start = false;
            }
            b'*' => {
                start = false;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'+' | b'~' => start = true,
            _ => {
                if start {
                    types += 1;
                    start = false;
                }
            }
        }
    }
    Some((ids, classes, types))
}
type Rank = (bool, bool, u32, u32, u32, usize);
#[derive(Default)]
struct Cascade {
    values: HashMap<String, (Rank, String)>,
}
impl Cascade {
    fn add(&mut self, style: &str, inline: bool, specificity: (u32, u32, u32), order: usize) {
        for (key, value) in style.split(';').filter_map(|s| s.split_once(':')) {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            let (value, important) = if let Some((v, flag)) = value.rsplit_once('!') {
                if flag.trim().eq_ignore_ascii_case("important") {
                    (v.trim(), true)
                } else {
                    (value, false)
                }
            } else {
                (value, false)
            };
            if !matches!(
                key.as_str(),
                "color" | "background-color" | "font-size" | "display" | "visibility"
            ) {
                continue;
            }
            if value.is_empty() {
                continue;
            }
            // Compare importance, inline origin, specificity, then source order.
            let rank = (
                important,
                inline,
                specificity.0,
                specificity.1,
                specificity.2,
                order,
            );
            if self.values.get(&key).is_none_or(|(old, _)| rank >= *old) {
                self.values.insert(key, (rank, value.to_owned()));
            }
        }
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|(_, v)| v.as_str())
    }
}
fn inline_cascade(style: &str) -> Cascade {
    let mut cascade = Cascade::default();
    cascade.add(style, true, (0, 0, 0), usize::MAX);
    cascade
}
fn color(value: &str) -> Option<(u8, u8, u8)> {
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "black" => Some((0, 0, 0)),
        "white" => Some((255, 255, 255)),
        "blue" => Some((0, 0, 255)),
        "red" => Some((255, 0, 0)),
        "green" => Some((0, 128, 0)),
        "gray" | "grey" => Some((128, 128, 128)),
        _ => {
            let h = v.strip_prefix('#')?;
            if !h.is_ascii() {
                return None;
            }
            match h.len() {
                3 => {
                    let mut c = h.chars();
                    Some((
                        (c.next()?.to_digit(16)? * 17) as u8,
                        (c.next()?.to_digit(16)? * 17) as u8,
                        (c.next()?.to_digit(16)? * 17) as u8,
                    ))
                }
                6 => Some((
                    u8::from_str_radix(&h[0..2], 16).ok()?,
                    u8::from_str_radix(&h[2..4], 16).ok()?,
                    u8::from_str_radix(&h[4..6], 16).ok()?,
                )),
                _ => None,
            }
        }
    }
}
fn font_size(value: &str, parent: i32) -> Option<i32> {
    let value = value.trim();
    let n = if let Some(v) = value.strip_suffix("px") {
        v.trim().parse::<f32>().ok()?
    } else if let Some(v) = value.strip_suffix("rem") {
        15.0 * v.trim().parse::<f32>().ok()?
    } else if let Some(v) = value.strip_suffix("em") {
        parent as f32 * v.trim().parse::<f32>().ok()?
    } else if let Some(v) = value.strip_suffix('%') {
        parent as f32 * v.trim().parse::<f32>().ok()? / 100.0
    } else {
        return None;
    };
    if !n.is_finite() {
        return None;
    }
    Some((n.round() as i32).clamp(10, 28))
}
fn appearance(c: &Cascade, parent: &Appearance) -> Appearance {
    // Only color and font size inherit; background remains transparent unless set.
    Appearance {
        foreground: c.get("color").and_then(color).or(parent.foreground),
        background: c.get("background-color").and_then(color),
        size: c
            .get("font-size")
            .and_then(|v| font_size(v, parent.size.unwrap_or(15)))
            .or(parent.size),
    }
}
fn newline(out: &mut String) {
    while out.ends_with(' ') {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}
#[cfg(test)]
pub fn render(html: &str) -> (String, Appearance) {
    render_document(&Html::parse_document(html))
}
pub fn render_document(doc: &Html) -> (String, Appearance) {
    let Some(body) = doc.select(&Selector::parse("body").unwrap()).next() else {
        return (String::new(), Appearance::default());
    };
    let mut cascades = HashMap::new();
    let mut rules_left = 256usize;
    let mut selectors_left = 256usize;
    let mut matches_left = 100000usize;
    let mut order = 0usize;
    // Bounded author stylesheet rules, ranked by supported selector specificity.
    for sheet in doc.select(&Selector::parse("style").unwrap()).take(16) {
        let css = sheet.text().collect::<String>();
        if css.len() > 128 * 1024 {
            continue;
        }
        for rule in css.split('}').take(128) {
            if rules_left == 0 {
                break;
            }
            rules_left -= 1;
            order += 1;
            let Some((selectors, style)) = rule.split_once('{') else {
                continue;
            };
            for raw in selectors.split(',').take(32) {
                if selectors_left == 0 || matches_left == 0 {
                    break;
                }
                selectors_left -= 1;
                let raw = raw.trim();
                if raw.len() > 512 {
                    continue;
                }
                let Some(rank) = specificity(raw) else {
                    continue;
                };
                let Ok(selector) = Selector::parse(raw) else {
                    continue;
                };
                for element in doc.select(&selector).take(matches_left.min(10000)) {
                    matches_left -= 1;
                    cascades
                        .entry(element.id())
                        .or_insert_with(Cascade::default)
                        .add(style, false, rank, order);
                }
            }
        }
    }
    // Inline declarations enter the same cascade; author !important beats normal inline.
    for element in doc.select(&Selector::parse("[style]").unwrap()).take(10000) {
        if let Some(style) = element.value().attr("style") {
            cascades
                .entry(element.id())
                .or_insert_with(Cascade::default)
                .add(style, true, (0, 0, 0), usize::MAX);
        }
    }
    let default = Cascade::default();
    let root = doc.root_element();
    let root_appearance = appearance(
        cascades.get(&root.id()).unwrap_or(&default),
        &Appearance::default(),
    );
    let mut page_appearance = appearance(
        cascades.get(&body.id()).unwrap_or(&default),
        &root_appearance,
    );
    // The text viewport paints the body background, falling back to the root background.
    page_appearance.background = page_appearance.background.or(root_appearance.background);
    let mut text = String::new();
    // AUDIT: bound text traversal and rendered output independently of transfer size.
    for node in body.descendants().take(100000) {
        if text.len() > 2 * 1024 * 1024 {
            text.push_str("\n[Rendering limit reached]");
            break;
        }
        let mut display_hidden = false;
        let mut inherited_visibility = None;
        // display:none suppresses the entire subtree. visibility is inherited but can be
        // overridden on a descendant, so the nearest explicit non-inherit value wins.
        for element in std::iter::once(node)
            .chain(node.ancestors())
            .filter_map(ElementRef::wrap)
            .take(256)
        {
            let tag = element.value().name();
            if matches!(
                tag,
                "script" | "style" | "head" | "svg" | "select" | "template" | "textarea"
            ) || element.value().attr("hidden").is_some()
            {
                display_hidden = true;
                break;
            }
            // Handle inline styles beyond the stylesheet matching budget conservatively.
            let fallback = element.value().attr("style").map(inline_cascade);
            let style = cascades.get(&element.id()).or(fallback.as_ref());
            if let Some(style) = style {
                if style
                    .get("display")
                    .is_some_and(|v| v.eq_ignore_ascii_case("none"))
                {
                    display_hidden = true;
                    break;
                }
                if inherited_visibility.is_none() {
                    if let Some(v) = style.get("visibility") {
                        if !v.eq_ignore_ascii_case("inherit") {
                            inherited_visibility = Some(
                                v.eq_ignore_ascii_case("hidden")
                                    || v.eq_ignore_ascii_case("collapse"),
                            );
                        }
                    }
                }
            }
        }
        let is_hidden = display_hidden || inherited_visibility == Some(true);
        if is_hidden {
            continue;
        }
        if let Some(e) = ElementRef::wrap(node) {
            match e.value().name() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "br" | "section"
                | "article" | "tr" | "pre" | "blockquote" => newline(&mut text),
                "li" => {
                    newline(&mut text);
                    text.push_str("• ");
                }
                "td" | "th" => {
                    if !text.ends_with('\n') && !text.is_empty() {
                        text.push_str(" | ");
                    }
                }
                "img" => {
                    if let Some(alt) = e.value().attr("alt") {
                        if !alt.trim().is_empty() {
                            text.push_str(&format!("[Image: {}] ", alt.trim()));
                        }
                    }
                }
                _ => {}
            }
        } else if let Some(value) = node.value().as_text() {
            let part = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if !part.is_empty() {
                text.push_str(&part);
                text.push(' ');
            }
        }
    }
    (text.trim().to_owned(), page_appearance)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn css_hidden_and_color() {
        let (text,style)=render("<style>.hide {display:none} body {color:#123456;font-size:18px}</style><p>Visible &amp; readable</p><p class=hide>Secret</p>");
        assert!(text.contains("Visible & readable"));
        assert!(!text.contains("Secret"));
        assert_eq!(style.foreground, Some((18, 52, 86)));
        assert_eq!(style.size, Some(18));
    }
    #[test]
    fn display_none_beats_visible() {
        assert!(
            !render("<p style='display:none;visibility:visible'>Secret</p>")
                .0
                .contains("Secret")
        );
    }
    #[test]
    fn specificity_and_important() {
        let html="<style>#x {display:none} p {display:block} html {color:#123456;font-size:20px} body {font-size:125%} .a {display:none!important}</style><p id=x>Hidden</p><p class=a style='display:block'>Also hidden</p><p>Visible</p>";
        let (text, style) = render(html);
        assert!(!text.contains("Hidden"));
        assert!(!text.contains("Also hidden"));
        assert!(text.contains("Visible"));
        assert_eq!(style.foreground, Some((18, 52, 86)));
        assert_eq!(style.size, Some(25));
    }
    #[test]
    fn inherited_visibility_override() {
        let (text,_)=render("<div style='visibility:hidden'>Secret<span style='visibility:visible'>Visible</span></div>");
        assert!(!text.contains("Secret"));
        assert!(text.contains("Visible"));
    }
    #[test]
    fn lists_tables_and_alt() {
        let (text,_)=render("<ul><li>One</li><li>Two</li></ul><table><tr><td>A</td><td>B</td></tr></table><img alt='Map'>");
        assert!(text.contains("• One"));
        assert!(text.contains("A | B") || text.contains("A  | B"));
        assert!(text.contains("[Image: Map]"));
    }
}
