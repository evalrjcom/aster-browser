//! Compact HTML and CSS rendering for the native text view.
use scraper::{ElementRef, Html, Selector};
use std::collections::HashMap;
use std::{ops::Range, sync::Arc};
use url::Url;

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
#[derive(Clone, Default)]
struct Cascade {
    values: HashMap<String, (Rank, Arc<str>)>,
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
            if value.is_empty() || value.len() > 64 {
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
                self.values.insert(key, (rank, Arc::from(value)));
            }
        }
    }
    fn merge(&mut self, other: &Self) {
        for (key, (rank, value)) in &other.values {
            if self.values.get(key).is_none_or(|(old, _)| rank >= old) {
                self.values.insert(key.clone(), (*rank, value.clone()));
            }
        }
    }
    fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(|(_, v)| v.as_ref())
    }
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
    } else {
        let v = value.strip_suffix('%')?;
        parent as f32 * v.trim().parse::<f32>().ok()? / 100.0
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
#[derive(Clone)]
pub struct Link {
    // FLTK text buffers index UTF-8 bytes.
    pub bytes: Range<usize>,
    pub target: Arc<str>,
}

#[derive(Default)]
struct DocumentText {
    text: String,
    links: Vec<Link>,
    pending_space: bool,
    limited: bool,
    remaining: usize,
}

#[derive(Clone, Copy)]
struct Visit<'a> {
    link: Option<&'a Arc<str>>,
    visible: bool,
    depth: usize,
    ordinal: Option<i32>,
}

impl DocumentText {
    fn newline(&mut self) {
        self.pending_space = false;
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
    }

    fn append(&mut self, value: &str, link: Option<&Arc<str>>) {
        const LIMIT: usize = 2 * 1024 * 1024;
        let start = self.text.len();
        for ch in value.chars() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                self.pending_space = !self.text.is_empty() && !self.text.ends_with('\n');
                continue;
            }
            let needed = usize::from(self.pending_space) + ch.len_utf8();
            if needed > LIMIT.saturating_sub(self.text.len()) {
                self.limited = true;
                break;
            }
            if std::mem::take(&mut self.pending_space) {
                self.text.push(' ');
            }
            self.text.push(ch);
        }
        let end = self.text.len();
        if let Some(target) = link.filter(|_| start < end) {
            if let Some(last) = self.links.last_mut() {
                if last.bytes.end == start && Arc::ptr_eq(&last.target, target) {
                    last.bytes.end = end;
                    return;
                }
            }
            if self.links.len() < 2048 {
                let start = start + usize::from(self.text.as_bytes()[start] == b' ');
                self.links.push(Link {
                    bytes: start..end,
                    target: target.clone(),
                });
            }
        }
    }

    fn visit(
        &mut self,
        element: ElementRef<'_>,
        style_for: &impl Fn(ElementRef<'_>) -> Cascade,
        base: Option<&Url>,
        parent: Visit<'_>,
    ) {
        let tag = element.value().name();
        if matches!(
            tag,
            "script" | "style" | "head" | "svg" | "select" | "template" | "textarea" | "button"
        ) || element.value().attr("hidden").is_some()
        {
            return;
        }
        let style = style_for(element);
        if style
            .get("display")
            .is_some_and(|v| v.eq_ignore_ascii_case("none"))
        {
            return;
        }
        let visible = match style
            .get("visibility")
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("hidden" | "collapse") => false,
            Some("visible") => true,
            _ => parent.visible,
        };
        // Carry visibility down once per element. A descendant may override visibility,
        // but display:none prunes the whole subtree.
        let target: Option<Arc<str>> = (tag == "a")
            .then(|| {
                let href = element.value().attr("href")?;
                if href.len() > 4096 {
                    return None;
                }
                let url = base?.join(href).ok().filter(crate::network::safe_url)?;
                Some(Arc::from(crate::unwrap_search_redirect(url.as_str())))
            })
            .flatten();
        let link = if tag == "a" {
            target.as_ref()
        } else {
            parent.link
        };
        let block = matches!(
            tag,
            "h1" | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "p"
                | "div"
                | "br"
                | "section"
                | "article"
                | "tr"
                | "pre"
                | "blockquote"
                | "ul"
                | "ol"
                | "li"
        );
        if block {
            self.newline();
        }
        if visible {
            match tag {
                "li" if parent.ordinal.is_some() => {
                    self.append(&format!("{}. ", parent.ordinal.unwrap()), None)
                }
                "li" if element
                    .parent()
                    .and_then(ElementRef::wrap)
                    .is_some_and(|p| p.value().name() == "ul") =>
                {
                    self.append("• ", None)
                }
                "img" => {
                    if let Some(alt) = element.value().attr("alt").filter(|v| !v.trim().is_empty())
                    {
                        self.append("[Image: ", link);
                        self.append(alt, link);
                        self.append("] ", link);
                    }
                }
                "td" | "th" if !self.text.ends_with('\n') && !self.text.is_empty() => {
                    self.append(" | ", None)
                }
                _ => {}
            }
        }
        let mut ordinal = element
            .value()
            .attr("start")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(1);
        for child in element.children() {
            if self.limited || self.remaining == 0 {
                self.limited = true;
                break;
            }
            self.remaining -= 1;
            if let Some(child) = ElementRef::wrap(child) {
                if parent.depth >= 128 {
                    self.limited = true;
                    break;
                }
                let number = if tag == "ol" && child.value().name() == "li" {
                    let number = ordinal;
                    ordinal = ordinal.saturating_add(1);
                    Some(number)
                } else {
                    None
                };
                self.visit(
                    child,
                    style_for,
                    base,
                    Visit {
                        link,
                        visible,
                        depth: parent.depth + 1,
                        ordinal: number,
                    },
                );
            } else if visible {
                if let Some(value) = child.value().as_text() {
                    self.append(value, link);
                }
            }
        }
        if block {
            self.newline();
        }
    }
}

#[cfg(test)]
pub fn render(html: &str) -> (String, Appearance) {
    let (body, appearance, _) = render_document(&Html::parse_document(html), "");
    (body, appearance)
}

pub fn render_document(doc: &Html, url: &str) -> (String, Appearance, Vec<Link>) {
    let Some(body) = doc.select(&Selector::parse("body").unwrap()).next() else {
        return (String::new(), Appearance::default(), Vec::new());
    };
    let mut cascades = HashMap::<_, Cascade>::new();
    let mut rules_left = 256usize;
    let mut selectors_left = 256usize;
    let mut matches_left = 100000usize;
    let mut order = 0usize;
    let mut candidates_left = 1_000_000usize;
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
                let mut declarations = Cascade::default();
                declarations.add(style, false, rank, order);
                if declarations.values.is_empty() {
                    continue;
                }
                for candidate in doc.root_element().descendants().take(candidates_left) {
                    candidates_left -= 1;
                    if let Some(element) =
                        ElementRef::wrap(candidate).filter(|e| selector.matches(e))
                    {
                        matches_left -= 1;
                        cascades
                            .entry(element.id())
                            .or_default()
                            .merge(&declarations);
                        if matches_left == 0 {
                            break;
                        }
                    }
                }
            }
        }
    }
    let style_for = |element: ElementRef<'_>| {
        let mut style = cascades.get(&element.id()).cloned().unwrap_or_default();
        if let Some(inline) = element.value().attr("style") {
            style.add(inline, true, (0, 0, 0), usize::MAX);
        }
        style
    };
    let root = doc.root_element();
    let root_style = style_for(root);
    let root_appearance = appearance(&root_style, &Appearance::default());
    let mut page_appearance = appearance(&style_for(body), &root_appearance);
    // The text viewport paints the body background, falling back to the root background.
    page_appearance.background = page_appearance.background.or(root_appearance.background);
    let base = crate::document_base(doc, url);
    let mut rendered = DocumentText {
        remaining: 100_000,
        ..DocumentText::default()
    };
    if !root_style
        .get("display")
        .is_some_and(|v| v.eq_ignore_ascii_case("none"))
        && root.value().attr("hidden").is_none()
    {
        let visible = !root_style.get("visibility").is_some_and(|v| {
            v.eq_ignore_ascii_case("hidden") || v.eq_ignore_ascii_case("collapse")
        });
        rendered.visit(
            body,
            &style_for,
            base.as_ref(),
            Visit {
                link: None,
                visible,
                depth: 0,
                ordinal: None,
            },
        );
    }
    if rendered.limited {
        rendered.newline();
        rendered.text.push_str("[Rendering limit reached]");
    } else if rendered.text.ends_with('\n') {
        rendered.text.pop();
    }
    (rendered.text, page_appearance, rendered.links)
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
    fn ordered_lists_and_adjacent_inline_text() {
        let (text, _) =
            render("<p><b>un</b>broken&nbsp;text</p><ol start=3><li>Three<li>Four</ol>After");
        assert_eq!(text, "unbroken\u{a0}text\n3. Three\n4. Four\nAfter");
    }

    #[test]
    fn text_budget_keeps_link_offsets_on_utf8_boundaries() {
        let html = format!("<a href='/target'>{}</a>", "界".repeat(750_000));
        let (text, _, links) =
            render_document(&Html::parse_document(&html), "https://example.org/");
        let range = links[0].bytes.clone();
        assert!(range.end <= 2 * 1024 * 1024 && text.is_char_boundary(range.end));
        assert!(text.ends_with("[Rendering limit reached]"));
    }

    #[test]
    fn lists_tables_and_alt() {
        let (text,_)=render("<ul><li>One</li><li>Two</li></ul><table><tr><td>A</td><td>B</td></tr></table><img alt='Map'>");
        assert!(text.contains("• One"));
        assert!(text.contains("A | B") || text.contains("A  | B"));
        assert!(text.contains("[Image: Map]"));
    }
}
