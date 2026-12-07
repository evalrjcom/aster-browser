//! Compact HTML and CSS rendering for the native text view.
use crate::{
    cancel::{Cancellation, Cancelled},
    css::{self, Cascade, Property, Value},
};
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

fn appearance(style: &Cascade, parent: &Appearance, root_size: i32) -> Appearance {
    let foreground = match style.get(Property::Color) {
        Some(Value::Color(rgb)) => Some(rgb),
        Some(Value::Initial) => Some((0, 0, 0)),
        _ => parent.foreground,
    };
    let background = match style.get(Property::Background) {
        Some(Value::Color(rgb)) => Some(rgb),
        Some(Value::Inherit) => parent.background,
        _ => None,
    };
    let size = match style.get(Property::FontSize) {
        Some(Value::Length(length)) => Some(length.pixels(parent.size.unwrap_or(15), root_size)),
        Some(Value::Initial) => Some(15),
        _ => parent.size,
    };
    Appearance {
        foreground,
        background,
        size,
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

    fn append(
        &mut self,
        value: &str,
        link: Option<&Arc<str>>,
        cancel: Cancellation<'_>,
    ) -> Result<(), Cancelled> {
        const LIMIT: usize = 2 * 1024 * 1024;
        let start = self.text.len();
        for (index, ch) in value.chars().enumerate() {
            if index.is_multiple_of(1024) {
                cancel.check()?;
            }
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
                    return Ok(());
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
        Ok(())
    }

    fn visit(
        &mut self,
        element: ElementRef<'_>,
        style_for: &impl Fn(ElementRef<'_>) -> Cascade,
        base: Option<&Url>,
        parent: Visit<'_>,
        cancel: Cancellation<'_>,
    ) -> Result<(), Cancelled> {
        cancel.check()?;
        let tag = element.value().name();
        if matches!(
            tag,
            "script" | "style" | "head" | "svg" | "select" | "template" | "textarea" | "button"
        ) || element.value().attr("hidden").is_some()
        {
            return Ok(());
        }
        let style = style_for(element);
        if style.get(Property::Display) == Some(Value::Visible(false)) {
            return Ok(());
        }
        let visible = match style.get(Property::Visibility) {
            Some(Value::Visible(visible)) => visible,
            Some(Value::Initial) => true,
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
                Some(Arc::from(crate::address::unwrap_search_redirect(
                    url.as_str(),
                )))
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
                    self.append(&format!("{}. ", parent.ordinal.unwrap()), None, cancel)?
                }
                "li" if element
                    .parent()
                    .and_then(ElementRef::wrap)
                    .is_some_and(|p| p.value().name() == "ul") =>
                {
                    self.append("• ", None, cancel)?
                }
                "img" => {
                    if let Some(alt) = element.value().attr("alt").filter(|v| !v.trim().is_empty())
                    {
                        self.append("[Image: ", link, cancel)?;
                        self.append(alt, link, cancel)?;
                        self.append("] ", link, cancel)?;
                    }
                }
                "td" | "th" if !self.text.ends_with('\n') && !self.text.is_empty() => {
                    self.append(" | ", None, cancel)?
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
            cancel.check()?;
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
                    cancel,
                )?;
            } else if visible {
                if let Some(value) = child.value().as_text() {
                    self.append(value, link, cancel)?;
                }
            }
        }
        if block {
            self.newline();
        }
        Ok(())
    }
}

#[cfg(test)]
pub fn render(html: &str) -> (String, Appearance) {
    let (body, appearance, _) = render_document(&Html::parse_document(html), "");
    (body, appearance)
}

pub fn render_document(doc: &Html, url: &str) -> (String, Appearance, Vec<Link>) {
    render_cancellable(doc, url, Cancellation::never()).expect("uncancellable render")
}

pub fn render_cancellable(
    doc: &Html,
    url: &str,
    cancel: Cancellation<'_>,
) -> Result<(String, Appearance, Vec<Link>), Cancelled> {
    cancel.check()?;
    let Some(body) = doc.select(&Selector::parse("body").unwrap()).next() else {
        return Ok((String::new(), Appearance::default(), Vec::new()));
    };
    let mut cascades = HashMap::<_, Cascade>::new();
    let mut rules_left = 256usize;
    let mut selectors_left = 256usize;
    let mut matches_left = 100000usize;
    let mut order = 0usize;
    let mut candidates_left = 1_000_000usize;
    // Bounded author stylesheet rules, ranked by supported selector specificity.
    for sheet in doc.select(&Selector::parse("style").unwrap()).take(16) {
        cancel.check()?;
        // Apply stylesheets for this screen viewport. Complex media conditions
        // require viewport-aware style invalidation and are skipped for now.
        if sheet.value().attr("media").is_some_and(|media| {
            !media.trim().is_empty()
                && !media.split(',').any(|term| {
                    term.trim().eq_ignore_ascii_case("all")
                        || term.trim().eq_ignore_ascii_case("screen")
                })
        }) {
            continue;
        }
        let css = sheet.text().collect::<String>();
        if css.len() > 128 * 1024 {
            continue;
        }
        for rule in css::rules(&css, rules_left.min(128)) {
            rules_left -= 1;
            order += 1;
            for selector in rule.selectors.slice().iter().take(32) {
                if selectors_left == 0 || matches_left == 0 || candidates_left == 0 {
                    break;
                }
                selectors_left -= 1;
                let mut declarations = Cascade::default();
                declarations.add(&rule.declarations, false, selector.specificity(), order);
                if declarations.is_empty() {
                    continue;
                }

                let mut caches = selectors::matching::SelectorCaches::default();
                let mut context = css::matching_context(&mut caches);
                for candidate in doc.root_element().descendants().take(candidates_left) {
                    if candidates_left.is_multiple_of(64) {
                        cancel.check()?;
                    }
                    candidates_left -= 1;
                    if let Some(element) = ElementRef::wrap(candidate).filter(|element| {
                        selectors::matching::matches_selector(
                            selector,
                            0,
                            None,
                            element,
                            &mut context,
                        )
                    }) {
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
        if let Some(inline) = element
            .value()
            .attr("style")
            .filter(|inline| inline.len() <= 16 * 1024)
        {
            style.add(&css::inline_declarations(inline), true, 0, usize::MAX);
        }
        style
    };
    let root = doc.root_element();
    let root_style = style_for(root);
    let root_appearance = appearance(&root_style, &Appearance::default(), 15);
    let mut page_appearance = appearance(
        &style_for(body),
        &root_appearance,
        root_appearance.size.unwrap_or(15),
    );
    // The text viewport paints the body background, falling back to the root background.
    page_appearance.background = page_appearance.background.or(root_appearance.background);
    let base = crate::document::document_base(doc, url);
    let mut rendered = DocumentText {
        remaining: 100_000,
        ..DocumentText::default()
    };
    if root_style.get(Property::Display) != Some(Value::Visible(false))
        && root.value().attr("hidden").is_none()
    {
        let visible = root_style.get(Property::Visibility) != Some(Value::Visible(false));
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
            cancel,
        )?;
    }
    if rendered.limited {
        rendered.newline();
        rendered.text.push_str("[Rendering limit reached]");
    } else if rendered.text.ends_with('\n') {
        rendered.text.pop();
    }
    cancel.check()?;
    Ok((rendered.text, page_appearance, rendered.links))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stylesheet_matching_and_document_text_can_be_cancelled() {
        for prefix in ["", "<style>main p { color: red }</style>"] {
            let doc = Html::parse_document(&format!(
                "{prefix}<main>{}</main>",
                "<p>text</p>".repeat(1024)
            ));
            let checks = std::cell::Cell::new(0);
            let stop = || {
                checks.set(checks.get() + 1);
                checks.get() == 8
            };
            assert!(matches!(
                render_cancellable(&doc, "", Cancellation::new(&stop)),
                Err(Cancelled)
            ));
            assert_eq!(checks.get(), 8);
        }
    }

    #[test]
    fn css_hidden_and_color() {
        let (text,style)=render("<style>.hide {display:none} body {color:#123456;font-size:18px}</style><p>Visible &amp; readable</p><p class=hide>Secret</p>");
        assert!(text.contains("Visible & readable"));
        assert!(!text.contains("Secret"));
        assert_eq!(style.foreground, Some((18, 52, 86)));
        assert_eq!(style.size, Some(18));
    }
    #[test]
    fn tokenized_rules_recover_and_use_real_selector_specificity() {
        let html = "<style>/* comment containing } */ [data-item]:first-child { display:/**/ none ! /* valid */ important }
            #two:is(.keep, #two) { color: blue } #two { color: red }
            @media screen { p { display: none } } body { color: green; color: invalid } html {font-size: 18px} body {font-size: 1.5rem}</style>
            <p data-item style='display:block'>Hidden</p><p id=two class=keep>Visible</p>";
        let (text, appearance) = render(html);
        assert_eq!(text, "Visible");
        assert_eq!(appearance.foreground, Some((0, 128, 0)));
        assert_eq!(appearance.size, Some(27));
        let (text, _) =
            render("<style media=print>p { display:none !important }</style><p>Screen</p>");
        assert_eq!(text, "Screen");
        let (text, _) = render("<style>:where(#x) { display:block } [id] { display:none } :where(#x) { display:block }</style><p id=x>Hidden</p>");
        assert!(text.is_empty());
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
