//! Basic non-JavaScript HTML form support. Not a complete HTML Living Standard implementation.
use scraper::{ElementRef, Html, Selector};
use std::io::Read;
use url::Url;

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
    pub action_override: Option<String>,
    pub method_override: Option<String>,
    pub enctype_override: Option<String>,
    pub no_validate: bool,
}
#[derive(Clone, Debug)]
pub struct Form {
    pub action: String,
    pub source: String,
    pub no_validate: bool,
    pub method: String,
    pub enctype: String,
    pub controls: Vec<Control>,
}
fn attr(el: &ElementRef<'_>, name: &str) -> String {
    el.value().attr(name).unwrap_or("").to_string()
}
fn label(el: &ElementRef<'_>) -> String {
    let placeholder = attr(el, "placeholder");
    if !placeholder.is_empty() {
        return placeholder;
    }
    let aria = attr(el, "aria-label");
    if !aria.is_empty() {
        return aria;
    }
    let name = attr(el, "name");
    if !name.is_empty() {
        return name;
    }
    attr(el, "id")
}
#[cfg(test)]
pub fn parse(html: &str, base: &str) -> Vec<Form> {
    parse_document(&Html::parse_document(html), base)
}
pub fn parse_document(document: &Html, base: &str) -> Vec<Form> {
    let form_sel = Selector::parse("form").unwrap();
    let control_sel = Selector::parse("input,textarea,select,button").unwrap();
    let option_sel = Selector::parse("option").unwrap();
    let mut forms = Vec::new();
    // AUDIT: bound form and control counts to limit native widget allocation.
    for form in document.select(&form_sel).take(16) {
        let mut over_budget = false;
        let action_attr = attr(&form, "action");
        let base_url = Url::parse(base).ok();
        let base_selector = Selector::parse("base[href]").unwrap();
        let document_base = document
            .select(&base_selector)
            .next()
            .and_then(|e| base_url.as_ref()?.join(e.value().attr("href")?).ok());
        let effective_base = document_base.or(base_url.clone());
        let action = if action_attr.is_empty() {
            base_url.clone()
        } else {
            effective_base
                .as_ref()
                .and_then(|u| u.join(&action_attr).ok())
        }
        .map(|u| u.to_string())
        .unwrap_or_default();
        let method = if attr(&form, "method").eq_ignore_ascii_case("post") {
            "POST"
        } else {
            "GET"
        }
        .to_string();
        let enctype = {
            let e = attr(&form, "enctype").to_ascii_lowercase();
            if e.is_empty() {
                "application/x-www-form-urlencoded".to_string()
            } else {
                e
            }
        };
        let mut controls = Vec::new();
        // HTML associates controls with their explicit form owner or nearest enclosing form.
        for el in document.select(&control_sel).take(4097) {
            let owns = if let Some(owner) = el.value().attr("form") {
                form.value().attr("id").is_some_and(|id| id == owner)
            } else {
                el.ancestors()
                    .filter_map(ElementRef::wrap)
                    .find(|p| p.value().name() == "form")
                    .is_some_and(|p| p.id() == form.id())
            };
            if !owns {
                continue;
            }
            if controls.len() >= 64 {
                over_budget = true;
                break;
            }
            let tag = el.value().name();
            let kind = if tag == "input" {
                let t = attr(&el, "type").to_ascii_lowercase();
                if t.is_empty() {
                    "text".to_string()
                } else {
                    t
                }
            } else if tag == "button" {
                let t = attr(&el, "type").to_ascii_lowercase();
                if t.is_empty() {
                    "submit".to_string()
                } else {
                    t
                }
            } else {
                tag.to_string()
            };
            if matches!(kind.as_str(), "reset" | "button" | "image") {
                continue;
            }
            let mut value = attr(&el, "value");
            let mut options = Vec::new();
            let mut selected_values = Vec::new();
            let multiple = matches!(kind.as_str(), "select" | "email")
                && el.value().attr("multiple").is_some();
            // Never trust a website-supplied file path.
            if kind == "file" {
                value.clear();
            }
            if kind == "textarea" {
                value = el.text().collect::<String>();
            }
            if kind == "select" {
                for (i, opt) in el.select(&option_sel).take(129).enumerate() {
                    if i >= 128 {
                        over_budget = true;
                        break;
                    }
                    if opt.value().attr("disabled").is_some()
                        || opt.ancestors().filter_map(ElementRef::wrap).any(|p| {
                            p.value().name() == "optgroup" && p.value().attr("disabled").is_some()
                        })
                    {
                        continue;
                    }
                    let text = opt.text().collect::<String>().trim().to_owned();
                    let val = opt.value().attr("value").unwrap_or(&text).to_owned();
                    let selected = opt.value().attr("selected").is_some();
                    if selected || (options.is_empty() && value.is_empty()) {
                        value = val.clone();
                    }
                    if selected {
                        selected_values.push(val.clone());
                    }
                    options.push((val, text));
                }
            }
            if kind == "checkbox" || kind == "radio" {
                value = el.value().attr("value").unwrap_or("on").to_owned();
            }
            let caption = if tag == "button" {
                el.text().collect::<String>().trim().to_owned()
            } else {
                let id = attr(&el, "id");
                let labels = Selector::parse("label[for]").unwrap();
                let linked = if id.is_empty() {
                    None
                } else {
                    document
                        .select(&labels)
                        .find(|l| l.value().attr("for") == Some(id.as_str()))
                };
                linked
                    .map(|l| l.text().collect::<String>().trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| label(&el))
            };
            // Disabled fieldset descendants are conservatively excluded (first-legend exception pending).
            let disabled = el.value().attr("disabled").is_some()
                || el.ancestors().filter_map(ElementRef::wrap).any(|p| {
                    p.value().name() == "fieldset" && p.value().attr("disabled").is_some()
                });
            controls.push(Control {
                name: attr(&el, "name"),
                label: caption,
                kind,
                value,
                options,
                checked: el.value().attr("checked").is_some(),
                disabled,
                required: el.value().attr("required").is_some(),
                multiple,
                selected_values,
                file: None,
                readonly: el.value().attr("readonly").is_some(),
                action_override: el.value().attr("formaction").map(|v| {
                    if v.is_empty() {
                        base.to_owned()
                    } else {
                        effective_base
                            .as_ref()
                            .and_then(|u| u.join(v).ok())
                            .map(|u| u.to_string())
                            .unwrap_or_default()
                    }
                }),
                method_override: el.value().attr("formmethod").map(|v| {
                    if v.eq_ignore_ascii_case("post") {
                        "POST".into()
                    } else {
                        "GET".into()
                    }
                }),
                enctype_override: el.value().attr("formenctype").map(str::to_ascii_lowercase),
                no_validate: el.value().attr("formnovalidate").is_some(),
            });
        }
        // AUDIT: omit oversized forms instead of submitting incomplete fields.
        if over_budget || document.select(&control_sel).take(4097).count() > 4096 {
            continue;
        }
        forms.push(Form {
            action,
            source: base.to_owned(),
            no_validate: form.value().attr("novalidate").is_some(),
            method,
            enctype,
            controls,
        });
    }
    forms
}
pub fn pairs(form: &Form, submit_index: Option<usize>) -> Vec<(String, String)> {
    let mut result = Vec::new();
    for (i, control) in form.controls.iter().enumerate() {
        if control.disabled || control.name.is_empty() {
            continue;
        }
        // FIX: only successful HTML controls are serialized; exclude non-data buttons.
        if matches!(control.kind.as_str(), "file" | "reset" | "button" | "image") {
            continue;
        }
        if control.kind == "submit" && Some(i) != submit_index {
            continue;
        }
        // FIX: unchecked and unnamed controls never contribute parameters.
        if matches!(control.kind.as_str(), "checkbox" | "radio") && !control.checked {
            continue;
        }
        if control.kind == "select" && control.multiple {
            // AUDIT: preserve option document order, not click order.
            result.extend(
                control
                    .options
                    .iter()
                    .filter(|(v, _)| control.selected_values.contains(v))
                    .map(|(v, _)| (control.name.clone(), v.clone())),
            );
        } else if control.kind != "select" || !control.options.is_empty() {
            result.push((control.name.clone(), control.value.clone()));
        }
    }
    result
}
pub fn effective(form: &Form, selected: Option<usize>) -> Form {
    let mut f = form.clone();
    if let Some(c) = selected
        .and_then(|i| form.controls.get(i))
        .filter(|c| !c.disabled && c.kind == "submit")
    {
        if let Some(v) = &c.action_override {
            f.action = v.clone();
        }
        if let Some(v) = &c.method_override {
            f.method = v.clone();
        }
        if let Some(v) = &c.enctype_override {
            f.enctype = v.clone();
        }
        f.no_validate |= c.no_validate;
    }
    f
}
pub fn validate(form: &Form, selected: Option<usize>) -> Result<(), String> {
    let f = effective(form, selected);
    if f.no_validate {
        return Ok(());
    }
    for c in &f.controls {
        if c.disabled
            || c.readonly
            || matches!(c.kind.as_str(), "hidden" | "submit" | "reset" | "button")
        {
            continue;
        }
        let present = match c.kind.as_str() {
            "checkbox" => c.checked,
            "radio" => f
                .controls
                .iter()
                .any(|r| !r.disabled && r.kind == "radio" && r.name == c.name && r.checked),
            "select" if c.multiple => !c.selected_values.is_empty(),
            "file" => c.file.is_some(),
            _ => !c.value.is_empty(),
        };
        if c.required && !present {
            return Err(format!("{} is required", c.label));
        }
        if !present {
            continue;
        }
        let valid = match c.kind.as_str() {
            "email" => {
                let valid = |v: &str| {
                    let v = v.trim();
                    v.split('@').count() == 2
                        && !v.starts_with('@')
                        && !v.ends_with('@')
                        && !v.contains(char::is_whitespace)
                };
                if c.multiple {
                    c.value.split(',').all(valid)
                } else {
                    valid(&c.value)
                }
            }
            "url" => Url::parse(&c.value).is_ok(),
            "number" | "range" => c.value.parse::<f64>().is_ok_and(f64::is_finite),
            _ => true,
        };
        if !valid {
            return Err(format!("{} has an invalid value", c.label));
        }
    }
    Ok(())
}
// Enforce credential policy at the network boundary, not only in the GUI.
fn validate_credentials(form: &Form, url: &Url) -> Result<(), String> {
    let password = form
        .controls
        .iter()
        .any(|c| c.kind == "password" && !c.disabled && !c.name.is_empty() && !c.value.is_empty());
    if password
        && (url.scheme() != "https"
            || form.method != "POST"
            || !Url::parse(&form.source)
                .is_ok_and(|source| crate::network::same_origin(&source, url)))
    {
        return Err("Password submission requires same-origin HTTPS and POST".into());
    }
    Ok(())
}
pub fn submit(
    client: &reqwest::blocking::Client,
    form: &Form,
    submit_index: Option<usize>,
) -> Result<(String, String, String, bool), String> {
    validate(form, submit_index)?;
    let effective_form = effective(form, submit_index);
    let form = &effective_form;
    let mut url = Url::parse(&form.action).map_err(|e| e.to_string())?;
    if !crate::network::safe_url(&url) {
        return Err("Only HTTP(S) form actions are allowed".into());
    }
    let uploads: Vec<_> = form
        .controls
        .iter()
        .filter(|c| c.kind == "file" && !c.disabled && !c.name.is_empty())
        .filter_map(|c| c.file.as_ref().map(|p| (&c.name, p)))
        .collect();
    if !uploads.is_empty()
        && (form.method != "POST"
            || !form.enctype.starts_with("multipart/form-data")
            || url.scheme() != "https"
            || !Url::parse(&form.source)
                .is_ok_and(|source| crate::network::same_origin(&source, &url)))
    {
        return Err("File uploads require same-origin HTTPS multipart POST".into());
    }
    validate_credentials(form, &url)?;
    let fields = pairs(form, submit_index);
    let response = if form.method == "POST" {
        if form.enctype.starts_with("multipart/form-data") {
            let mut multipart = reqwest::blocking::multipart::Form::new();
            for (name, value) in fields {
                multipart = multipart.text(name, value);
            }
            // File picker paths are user-selected; read bounded bytes before submission.
            let mut total = 0usize;
            for (name, path) in uploads {
                let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                let mut bytes = Vec::new();
                (&mut file)
                    .take((8 * 1024 * 1024 - total + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                total += bytes.len();
                if total > 8 * 1024 * 1024 {
                    return Err("Upload exceeds 8 MiB".into());
                }
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("upload")
                    .to_owned();
                multipart = multipart.part(
                    name.clone(),
                    reqwest::blocking::multipart::Part::bytes(bytes).file_name(filename),
                );
            }
            client.post(url).multipart(multipart).send()
        } else if form.enctype.starts_with("text/plain") {
            let body = fields
                .iter()
                .map(|(k, v)| format!("{k}={v}\r\n"))
                .collect::<String>();
            client
                .post(url)
                .header("Content-Type", "text/plain")
                .body(body)
                .send()
        } else {
            client.post(url).form(&fields).send()
        }
    } else {
        // GET form data replaces the action query.
        url.set_query(None);
        url.query_pairs_mut()
            .extend_pairs(fields.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        client.get(url).send()
    }
    .map_err(|e| e.to_string())?;
    if !crate::network::text_content(&response) {
        return Err("Form response is not a supported text document".into());
    }
    let status = response.status().to_string();
    let final_url = response.url().to_string();
    let is_html = crate::network::is_html(&response);
    let html = crate::network::read_document(response)?;
    Ok((final_url, html, status, is_html))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_policy() {
        for (scheme, method, allowed) in [
            ("http", "post", false),
            ("https", "get", false),
            ("https", "post", true),
        ] {
            let html = format!(
                "<form method='{method}'><input type='password' name='pw' value='test'></form>"
            );
            let form = parse(&html, &format!("{scheme}://example.org/")).remove(0);
            assert_eq!(
                validate_credentials(&form, &Url::parse(&form.action).unwrap()).is_ok(),
                allowed
            );
        }
    }
    #[test]
    fn parses_duckduckgo_style_search() {
        let forms = parse(
            r#"<form action="/lite/" method="post">
          <input name="q" type="text" placeholder="Search">
          <input type="hidden" name="kl" value="us-en">
          <input type="submit" name="btnG" value="Search"></form>"#,
            "https://lite.duckduckgo.com/lite/",
        );
        assert_eq!(forms[0].method, "POST");
        assert_eq!(forms[0].action, "https://lite.duckduckgo.com/lite/");
        assert_eq!(forms[0].controls.len(), 3);
        assert_eq!(pairs(&forms[0], Some(2)).len(), 3);
        assert_eq!(pairs(&forms[0], None).len(), 2);
    }
    #[test]
    fn skips_disabled_and_unchecked() {
        let mut f = parse(
            r#"<form><input name="a" value="1" disabled>
          <input name="b" type="checkbox"><input name="c" value="yes"></form>"#,
            "https://example.org/",
        );
        assert_eq!(pairs(&f[0], None), vec![("c".into(), "yes".into())]);
        f[0].controls[1].checked = true;
        assert_eq!(pairs(&f[0], None).len(), 2);
    }
    #[test]
    fn selected_option_overrides_first_option() {
        let forms = parse(
            r#"<form><select name="region"><option value="all">All</option><option value="us" selected>US</option></select></form>"#,
            "https://example.org/",
        );
        assert_eq!(pairs(&forms[0], None), vec![("region".into(), "us".into())]);
    }
    #[test]
    fn resolves_relative_actions() {
        assert_eq!(
            parse(
                "<form action='../search'></form>",
                "https://example.org/a/b"
            )
            .remove(0)
            .action,
            "https://example.org/search"
        );
    }
}

#[cfg(test)]
mod additional_tests {
    use super::*;
    #[test]
    fn multiple_and_untrusted_file() {
        let f=parse("<form><select name='x' multiple><option selected value='a'>A</option><option selected value='b'>B</option></select><input type=file name=f value='C:/private'></form>","https://example.org/").remove(0);
        assert_eq!(
            pairs(&f, None),
            vec![("x".into(), "a".into()), ("x".into(), "b".into())]
        );
        assert!(f.controls[1].file.is_none());
        assert!(f.controls[1].value.is_empty());
    }
    #[test]
    fn cross_origin_password_rejected() {
        let f=parse("<form method=post action='https://other.org/'><input type=password name=p value=test></form>","https://example.org/").remove(0);
        assert!(validate_credentials(&f, &Url::parse(&f.action).unwrap()).is_err());
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    #[test]
    fn owner_overrides_and_validation() {
        let html="<form id='f'><input name='email' type=email required value='bad'><button formaction='/other' formmethod='post' formnovalidate>Send</button></form><input form=f name=external value=yes>";
        let f = parse(html, "https://example.org/").remove(0);
        assert_eq!(f.controls.len(), 3);
        assert!(validate(&f, None).is_err());
        assert!(validate(&f, Some(1)).is_ok());
        assert_eq!(effective(&f, Some(1)).action, "https://example.org/other");
        assert_eq!(effective(&f, Some(1)).method, "POST");
    }
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    #[test]
    fn multiple_email_and_order() {
        let mut f=parse("<form><input type=email multiple name=e value='a@x.org,b@y.org'><select multiple name=s><option value=a>A</option><option value=b>B</option></select></form>","https://example.org/").remove(0);
        assert!(validate(&f, None).is_ok());
        f.controls[1].selected_values = vec!["b".into(), "a".into()];
        assert_eq!(
            pairs(&f, None)[1..],
            [("s".into(), "a".into()), ("s".into(), "b".into())]
        );
    }
    #[test]
    fn bounded_controls() {
        let html = format!("<form>{}</form>", "<input name=x>".repeat(100));
        assert!(parse(&html, "https://example.org/").is_empty());
    }
}
