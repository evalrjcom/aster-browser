//! Basic non-JavaScript HTML form support. Not a complete HTML Living Standard implementation.
use scraper::{Html, Selector, ElementRef};
use url::Url;
use std::io::Read;

#[derive(Clone, Debug)]
pub struct Control {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub value: String,
    pub options: Vec<(String, String)>,
    pub checked: bool,
    pub disabled: bool,
    pub required: bool,
    pub multiple: bool,
    pub selected_values: Vec<String>,
    pub file: Option<std::path::PathBuf>,
    pub readonly: bool,
}
#[derive(Clone, Debug)]
pub struct Form {
    pub action: String,
    pub source: String,
    pub method: String,
    pub enctype: String,
    pub controls: Vec<Control>,
}
fn attr(el: &ElementRef<'_>, name: &str) -> String {
    el.value().attr(name).unwrap_or("").to_string()
}
fn label(el: &ElementRef<'_>) -> String {
    let placeholder = attr(el, "placeholder");
    if !placeholder.is_empty() { return placeholder; }
    let aria = attr(el, "aria-label");
    if !aria.is_empty() { return aria; }
    let name = attr(el, "name");
    if !name.is_empty() { return name; }
    attr(el, "id")
}
pub fn parse(html: &str, base: &str) -> Vec<Form> {
    let document = Html::parse_document(html);
    let form_sel = Selector::parse("form").unwrap();
    let control_sel = Selector::parse("input,textarea,select,button").unwrap();
    let option_sel = Selector::parse("option").unwrap();
    let mut forms = Vec::new();
    for form in document.select(&form_sel) {
        let action_attr = attr(&form, "action");
        let base_url = Url::parse(base).ok();
        let base_selector=Selector::parse("base[href]").unwrap();
        let document_base=document.select(&base_selector).next().and_then(|e|base_url.as_ref()?.join(e.value().attr("href")?).ok());
        let action = if action_attr.is_empty() { base_url.clone() } else { document_base.or(base_url).and_then(|u| u.join(&action_attr).ok()) }
            .map(|u| u.to_string()).unwrap_or_else(|| base.to_owned());
        let method = if attr(&form, "method").eq_ignore_ascii_case("post") { "POST" } else { "GET" }.to_string();
        let enctype = { let e = attr(&form, "enctype").to_ascii_lowercase(); if e.is_empty() { "application/x-www-form-urlencoded".to_string() } else { e } };
        let mut controls = Vec::new();
        for el in form.select(&control_sel) {
            let tag = el.value().name();
            let kind = if tag == "input" {
                let t = attr(&el, "type").to_ascii_lowercase();
                if t.is_empty() { "text".to_string() } else { t }
            } else if tag == "button" {
                let t = attr(&el, "type").to_ascii_lowercase();
                if t.is_empty() { "submit".to_string() } else { t }
            } else { tag.to_string() };
            if matches!(kind.as_str(), "reset" | "button" | "image") { continue; }
            let mut value = attr(&el, "value");
            let mut options = Vec::new();
            let mut selected_values = Vec::new();
            let multiple = kind == "select" && el.value().attr("multiple").is_some();
            // Never trust a website-supplied file path.
            if kind == "file" { value.clear(); }
            if kind == "textarea" { value = el.text().collect::<String>(); }
            if kind == "select" {
                for opt in el.select(&option_sel) {
                    if opt.value().attr("disabled").is_some() || opt.ancestors().filter_map(ElementRef::wrap).any(|p| p.value().name()=="optgroup" && p.value().attr("disabled").is_some()) { continue; }
                    let text = opt.text().collect::<String>().trim().to_owned();
                    let val = opt.value().attr("value").unwrap_or(&text).to_owned();
                    let selected = opt.value().attr("selected").is_some();
                    if selected || (options.is_empty() && value.is_empty()) { value = val.clone(); }
                    if selected { selected_values.push(val.clone()); }
                    options.push((val, text));
                }
            }
            if kind == "checkbox" || kind == "radio" {
                value = el.value().attr("value").unwrap_or("on").to_owned();
            }
            let caption=if tag=="button" { el.text().collect::<String>().trim().to_owned() } else { label(&el) };
            controls.push(Control {
                name: attr(&el, "name"),
                label: caption,
                kind, value, options,
                checked: el.value().attr("checked").is_some(),
                disabled: el.value().attr("disabled").is_some(),
                required: el.value().attr("required").is_some(),
                multiple, selected_values, file: None, readonly: el.value().attr("readonly").is_some(),
            });
        }
        forms.push(Form { action, source: base.to_owned(), method, enctype, controls });
    }
    forms
}
pub fn pairs(form: &Form, submit_index: Option<usize>) -> Vec<(String, String)> {
    let mut result = Vec::new();
    for (i, control) in form.controls.iter().enumerate() {
        if control.disabled || control.name.is_empty() { continue; }
        // FIX: only successful HTML controls are serialized; exclude non-data buttons.
        if matches!(control.kind.as_str(), "file" | "reset" | "button" | "image") { continue; }
        if control.kind == "submit" && Some(i) != submit_index { continue; }
        // FIX: unchecked and unnamed controls never contribute parameters.
        if matches!(control.kind.as_str(), "checkbox" | "radio") && !control.checked { continue; }
        if control.kind == "select" && control.multiple {
            result.extend(control.selected_values.iter().cloned().map(|v|(control.name.clone(),v)));
        } else if control.kind != "select" || !control.options.is_empty() {
            result.push((control.name.clone(), control.value.clone()));
        }
    }
    result
}
// Enforce credential policy at the network boundary, not only in the GUI.
fn validate_credentials(form: &Form, url: &Url) -> Result<(), String> {
    let password = form.controls.iter().any(|c| c.kind == "password" && !c.disabled && !c.name.is_empty() && !c.value.is_empty());
    if password && (url.scheme() != "https" || form.method != "POST" || !Url::parse(&form.source).is_ok_and(|source| crate::network::same_origin(&source,url))) {
        return Err("Password submission requires same-origin HTTPS and POST".into());
    }
    Ok(())
}
pub fn submit(client: &reqwest::blocking::Client, form: &Form, submit_index: Option<usize>) -> Result<(String, String, String), String> {
    let mut url = Url::parse(&form.action).map_err(|e| e.to_string())?;
    if !crate::network::safe_url(&url) { return Err("Only HTTP(S) form actions are allowed".into()); }
    let uploads:Vec<_>=form.controls.iter().filter(|c| c.kind=="file" && !c.disabled && !c.name.is_empty()).filter_map(|c|c.file.as_ref().map(|p|(&c.name,p))).collect();
    if !uploads.is_empty() && (form.method!="POST" || !form.enctype.starts_with("multipart/form-data") || url.scheme()!="https" || !Url::parse(&form.source).is_ok_and(|source|crate::network::same_origin(&source,&url))) {
        return Err("File uploads require same-origin HTTPS multipart POST".into());
    }
    validate_credentials(form, &url)?;
    let fields = pairs(form, submit_index);
    let mut response = if form.method == "POST" {
        if form.enctype.starts_with("multipart/form-data") {
            let mut multipart = reqwest::blocking::multipart::Form::new();
            for (name, value) in fields { multipart = multipart.text(name, value); }
            // File picker paths are user-selected; read bounded bytes before submission.
            let mut total=0usize;
            for (name,path) in uploads {
                let mut file=std::fs::File::open(path).map_err(|e|e.to_string())?;
                let mut bytes=Vec::new();
                (&mut file).take((8*1024*1024-total+1) as u64).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
                total+=bytes.len();
                if total>8*1024*1024 { return Err("Upload exceeds 8 MiB".into()); }
                let filename=path.file_name().and_then(|n|n.to_str()).unwrap_or("upload").to_owned();
                multipart=multipart.part(name.clone(),reqwest::blocking::multipart::Part::bytes(bytes).file_name(filename));
            }
            client.post(url).multipart(multipart).send()
        } else if form.enctype.starts_with("text/plain") {
            let body = fields.iter().map(|(k,v)| format!("{k}={v}\r\n")).collect::<String>();
            client.post(url).header("Content-Type", "text/plain").body(body).send()
        } else {
            client.post(url).form(&fields).send()
        }
    } else {
        // GET form data replaces the action query.
        url.set_query(None);
        url.query_pairs_mut().extend_pairs(fields.iter().map(|(k,v)| (k.as_str(),v.as_str())));
        client.get(url).send()
    }.map_err(|e| e.to_string())?;
    if !crate::network::text_content(&response) { return Err("Form response is not a supported text document".into()); }
    let status = response.status().to_string();
    let final_url = response.url().to_string();
    // FIX: limit response bodies to prevent unbounded allocations.
    if response.content_length().is_some_and(|n| n > 8 * 1024 * 1024) {
        return Err("Response exceeds 8 MiB safety limit".into());
    }
    let mut bytes = Vec::new();
    // FIX: stream no more than 8 MiB + 1 byte; Content-Length may be absent.
    (&mut response).take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 { return Err("Response exceeds 8 MiB safety limit".into()); }
    let html = String::from_utf8_lossy(&bytes).into_owned();
    Ok((final_url, html, status))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_policy() {
        for (scheme, method, allowed) in [("http", "post", false), ("https", "get", false), ("https", "post", true)] {
            let html = format!("<form method='{method}'><input type='password' name='pw' value='test'></form>");
            let form = parse(&html, &format!("{scheme}://example.org/")).remove(0);
            assert_eq!(validate_credentials(&form, &Url::parse(&form.action).unwrap()).is_ok(), allowed);
        }
    }
    #[test]
    fn parses_duckduckgo_style_search() {
        let forms = parse(r#"<form action="/lite/" method="post">
          <input name="q" type="text" placeholder="Search">
          <input type="hidden" name="kl" value="us-en">
          <input type="submit" name="btnG" value="Search"></form>"#, "https://lite.duckduckgo.com/lite/");
        assert_eq!(forms[0].method, "POST");
        assert_eq!(forms[0].action, "https://lite.duckduckgo.com/lite/");
        assert_eq!(forms[0].controls.len(), 3);
        assert_eq!(pairs(&forms[0], Some(2)).len(), 3);
        assert_eq!(pairs(&forms[0], None).len(), 2);
    }
    #[test]
    fn skips_disabled_and_unchecked() {
        let mut f = parse(r#"<form><input name="a" value="1" disabled>
          <input name="b" type="checkbox"><input name="c" value="yes"></form>"#, "https://example.org/");
        assert_eq!(pairs(&f[0], None), vec![("c".into(), "yes".into())]);
        f[0].controls[1].checked = true;
        assert_eq!(pairs(&f[0], None).len(), 2);
    }
    #[test]
    fn selected_option_overrides_first_option() {
        let forms = parse(r#"<form><select name="region"><option value="all">All</option><option value="us" selected>US</option></select></form>"#, "https://example.org/");
        assert_eq!(pairs(&forms[0], None), vec![("region".into(), "us".into())]);
    }
    #[test]
    fn resolves_relative_actions() {
        assert_eq!(parse("<form action='../search'></form>", "https://example.org/a/b").remove(0).action, "https://example.org/search");
    }
}

#[cfg(test)]
mod additional_tests {
    use super::*;
    #[test] fn multiple_and_untrusted_file() {
        let f=parse("<form><select name='x' multiple><option selected value='a'>A</option><option selected value='b'>B</option></select><input type=file name=f value='C:/private'></form>","https://example.org/").remove(0);
        assert_eq!(pairs(&f,None),vec![("x".into(),"a".into()),("x".into(),"b".into())]);
        assert!(f.controls[1].file.is_none());assert!(f.controls[1].value.is_empty());
    }
    #[test] fn cross_origin_password_rejected() {
        let f=parse("<form method=post action='https://other.org/'><input type=password name=p value=test></form>","https://example.org/").remove(0);
        assert!(validate_credentials(&f,&Url::parse(&f.action).unwrap()).is_err());
    }
}
