//! Compact HTML and CSS rendering for the native text view.
use scraper::{ElementRef, Html, Selector};
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Appearance {
    pub foreground: Option<(u8,u8,u8)>,
    pub background: Option<(u8,u8,u8)>,
    pub size: Option<i32>,
}

fn declarations(style: &str) -> impl Iterator<Item=(&str,&str)> {
    style.split(';').filter_map(|s| s.split_once(':')).map(|(k,v)| (k.trim(),v.trim()))
}

fn visibility(style: &str) -> Option<bool> {
    let mut display = None;
    let mut visibility = None;
    for (key, value) in declarations(style) {
        let value = value.split('!').next().unwrap_or("").trim();
        if key.eq_ignore_ascii_case("display") { display = Some(value.eq_ignore_ascii_case("none")); }
        if key.eq_ignore_ascii_case("visibility") { visibility = Some(value.eq_ignore_ascii_case("hidden") || value.eq_ignore_ascii_case("collapse")); }
    }
    // AUDIT: visibility:visible must not undo display:none on the same element.
    if display==Some(true)||visibility==Some(true){Some(true)}else{display.or(visibility)}
}

fn color(value: &str) -> Option<(u8,u8,u8)> {
    let v = value.trim().to_ascii_lowercase();
    match v.as_str() {
        "black" => Some((0,0,0)), "white" => Some((255,255,255)),
        "blue" => Some((0,0,255)), "red" => Some((255,0,0)),
        "green" => Some((0,128,0)), "gray" | "grey" => Some((128,128,128)),
        _ => {
            let h = v.strip_prefix('#')?;
            if !h.is_ascii() { return None; }
            match h.len() {
                3 => { let mut c = h.chars(); Some(((c.next()?.to_digit(16)?*17) as u8,(c.next()?.to_digit(16)?*17) as u8,(c.next()?.to_digit(16)?*17) as u8)) }
                6 => Some((u8::from_str_radix(&h[0..2],16).ok()?,u8::from_str_radix(&h[2..4],16).ok()?,u8::from_str_radix(&h[4..6],16).ok()?)),
                _ => None,
            }
        }
    }
}
fn apply_style(style: &str, a: &mut Appearance) {
    for (key, value) in declarations(style) {
        let value = value.split('!').next().unwrap_or("").trim();
        match key.to_ascii_lowercase().as_str() {
            "color" => { if let Some(c) = color(value) { a.foreground = Some(c); } }
            "background-color" => { if let Some(c) = color(value) { a.background = Some(c); } }
            "font-size" => { if let Some(n) = value.strip_suffix("px").and_then(|x| x.trim().parse::<f32>().ok()).filter(|n| n.is_finite()) { a.size = Some((n.round() as i32).clamp(10,28)); } }
            _ => {}
        }
    }
}

fn newline(out: &mut String) {
    while out.ends_with(' ') { out.pop(); }
    if !out.is_empty() && !out.ends_with('\n') { out.push('\n'); }
}
#[cfg(test)]
pub fn render(html:&str)->(String,Appearance){render_document(&Html::parse_document(html))}
pub fn render_document(doc:&Html)->(String,Appearance){
    let Some(body) = doc.select(&Selector::parse("body").unwrap()).next() else { return (String::new(), Appearance::default()) };
    let mut hidden = HashMap::new();
    let mut rules_left=256usize;
    let mut appearance = Appearance::default();
    // Limited CSS cascade: source order, then inline style. No external sheets or media rules.
    for sheet in doc.select(&Selector::parse("style").unwrap()).take(16) {
        let css = sheet.text().collect::<String>();
        if css.len() > 128*1024 { continue; }
        for rule in css.split('}').take(128) {
            if rules_left==0 {break;}
            rules_left-=1;
            let Some((selector,style)) = rule.split_once('{') else { continue };
            let Ok(selector) = Selector::parse(selector.trim()) else { continue };
            for element in doc.select(&selector).take(10000) {
                if let Some(v) = visibility(style) { hidden.insert(element.id(), v); }
                if element.id() == body.id() { apply_style(style,&mut appearance); }
            }
        }
    }
    if let Some(style) = body.value().attr("style") { apply_style(style,&mut appearance); }
    let mut text = String::new();
    // AUDIT: bound text traversal and rendered output independently of transfer size.
    for node in body.descendants().take(100000) {
        if text.len()>2*1024*1024 {text.push_str("\n[Rendering limit reached]");break;}
        let is_hidden = std::iter::once(node).chain(node.ancestors()).filter_map(ElementRef::wrap).any(|e| {
            let tag = e.value().name();
            matches!(tag,"script"|"style"|"head"|"svg"|"select"|"template"|"textarea")
                || e.value().attr("hidden").is_some()
                || e.value().attr("style").and_then(visibility).unwrap_or_else(|| *hidden.get(&e.id()).unwrap_or(&false))
        });
        if is_hidden { continue; }
        if let Some(e) = ElementRef::wrap(node) {
            match e.value().name() {
                "h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"p"|"div"|"br"|"section"|"article"|"tr"|"pre"|"blockquote" => newline(&mut text),
                "li" => { newline(&mut text); text.push_str("• "); }
                "td"|"th" => { if !text.ends_with('\n') && !text.is_empty() { text.push_str(" | "); } }
                "img" => { if let Some(alt) = e.value().attr("alt") { if !alt.trim().is_empty() { text.push_str(&format!("[Image: {}] ",alt.trim())); } } }
                _ => {}
            }
        } else if let Some(value) = node.value().as_text() {
            let part = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if !part.is_empty() { text.push_str(&part); text.push(' '); }
        }
    }
    (text.trim().to_owned(), appearance)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn css_hidden_and_color() {
        let (text,style)=render("<style>.hide {display:none} body {color:#123456;font-size:18px}</style><p>Visible &amp; readable</p><p class=hide>Secret</p>");
        assert!(text.contains("Visible & readable"));
        assert!(!text.contains("Secret"));
        assert_eq!(style.foreground,Some((18,52,86)));
        assert_eq!(style.size,Some(18));
    }
    #[test] fn display_none_beats_visible(){assert!(!render("<p style='display:none;visibility:visible'>Secret</p>").0.contains("Secret"));}
    #[test] fn lists_tables_and_alt() {
        let (text,_)=render("<ul><li>One</li><li>Two</li></ul><table><tr><td>A</td><td>B</td></tr></table><img alt='Map'>");
        assert!(text.contains("• One"));
        assert!(text.contains("A | B") || text.contains("A  | B"));
        assert!(text.contains("[Image: Map]"));
    }
}
