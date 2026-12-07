mod cookies;
mod css;
mod forms;
mod history;
#[cfg(test)]
mod integration_tests;
mod network;
mod render;
mod script;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod worker_sandbox;
use base64::Engine as _;
use fltk::{
    app,
    browser::HoldBrowser,
    button::{Button, CheckButton},
    enums::{Align, CallbackTrigger, Color, Event, Font, Key},
    frame::Frame,
    group::{Flex, Scroll},
    input::{Input, MultilineInput, SecretInput},
    prelude::*,
    text::{PositionType, StyleTableEntryExt, TextAttr, TextBuffer, TextDisplay},
    window::Window,
};
use scraper::{Html, Selector};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};
use url::Url;

#[derive(Clone)]
struct Page {
    request_id: u64,
    url: String,
    title: String,
    body: String,
    status: String,
    forms: Vec<forms::Form>,
    links: Vec<render::Link>,
    appearance: render::Appearance,
    cache_seconds: u64,
    downloadable: bool,
}

// Search prefixes: ddg:, google:, bing:, brave:, yahoo:, ecosia:, startpage:.
fn resolve_address(input: &str) -> String {
    let input = input.trim();
    if input.is_empty() {
        return "https://lite.duckduckgo.com/lite/".into();
    }
    if let Some((prefix, query)) = input.split_once(':') {
        let base = match prefix.to_ascii_lowercase().as_str() {
            "ddg" | "duckduckgo" => Some("https://lite.duckduckgo.com/lite/"),
            "google" => Some("https://www.google.com/search"),
            "bing" => Some("https://www.bing.com/search"),
            "brave" => Some("https://search.brave.com/search"),
            "yahoo" => Some("https://search.yahoo.com/search"),
            "ecosia" => Some("https://www.ecosia.org/search"),
            "startpage" => Some("https://www.startpage.com/sp/search"),
            _ => None,
        };
        if let Some(base) = base {
            let mut url = Url::parse(base).unwrap();
            url.query_pairs_mut().append_pair(
                if prefix.eq_ignore_ascii_case("yahoo") {
                    "p"
                } else {
                    "q"
                },
                query.trim(),
            );
            return url.to_string();
        }
    }
    if input.split_once("://").is_some_and(|(scheme, _)| {
        scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    }) {
        return input.to_owned();
    }
    if !input.contains(char::is_whitespace) {
        let candidate = format!("https://{input}");
        if Url::parse(&candidate).is_ok_and(|url| match url.host() {
            Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => true,
            Some(url::Host::Domain(domain)) => domain == "localhost" || domain.contains('.'),
            None => false,
        }) {
            return candidate;
        }
    }
    let mut url = Url::parse("https://lite.duckduckgo.com/lite/").unwrap();
    url.query_pairs_mut().append_pair("q", input);
    url.to_string()
}
fn unwrap_search_redirect(input: &str) -> String {
    let mut current = input.to_string();
    for _ in 0..3 {
        let parsed = match Url::parse(&current) {
            Ok(url) => url,
            Err(_) => break,
        };
        if !network::safe_url(&parsed) {
            break;
        }
        let safe_target = |target: &Url| {
            network::safe_url(target) && !(parsed.scheme() == "https" && target.scheme() == "http")
        };
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let is_ddg = matches!(
            host.as_str(),
            "duckduckgo.com"
                | "www.duckduckgo.com"
                | "links.duckduckgo.com"
                | "lite.duckduckgo.com"
        );
        let is_google = host == "www.google.com" || host == "google.com";
        let is_bing = host == "www.bing.com" || host == "bing.com";
        let candidate = if is_ddg && parsed.path().starts_with("/l/") {
            parsed
                .query_pairs()
                .filter(|(k, _)| k == "uddg")
                .find_map(|(_, v)| Url::parse(&v).ok().filter(safe_target))
        } else if is_google && parsed.path() == "/url" {
            parsed
                .query_pairs()
                .filter(|(k, _)| k == "q" || k == "url")
                .find_map(|(_, v)| Url::parse(&v).ok().filter(safe_target))
        } else if is_bing && parsed.path() == "/ck/a" {
            parsed
                .query_pairs()
                .filter(|(k, _)| k == "u")
                .find_map(|(_, v)| {
                    let encoded = v.strip_prefix("a1")?;
                    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(encoded.trim_end_matches('='))
                        .ok()
                        .or_else(|| {
                            base64::engine::general_purpose::STANDARD_NO_PAD
                                .decode(encoded.trim_end_matches('='))
                                .ok()
                        })?;
                    Url::parse(std::str::from_utf8(&decoded).ok()?)
                        .ok()
                        .filter(safe_target)
                })
        } else {
            None
        };
        let Some(target) = candidate else { break };
        current = target.to_string();
    }
    current
}
// Prefer the text-only search endpoint without relying on a response banner.
fn normalize_duckduckgo(mut url: Url) -> Url {
    if matches!(
        url.host_str(),
        Some("duckduckgo.com" | "www.duckduckgo.com")
    ) && matches!(url.path(), "/" | "/html/")
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.set_scheme("https").is_ok()
        && url.set_host(Some("lite.duckduckgo.com")).is_ok()
    {
        let _ = url.set_port(None);
        url.set_path("/lite/");
    }
    url
}

fn fetch_page(
    runtime: &tokio::runtime::Runtime,
    client: &reqwest::Client,
    url: String,
    redirect_depth: u8,
    counter: &AtomicU64,
    id: u64,
    experimental: bool,
) -> Page {
    let error = |message: String| Page {
        request_id: 0,
        url: url.clone(),
        title: "Error".into(),
        body: message.clone(),
        status: message,
        forms: Vec::new(),
        links: Vec::new(),
        appearance: render::Appearance::default(),
        cache_seconds: 0,
        downloadable: false,
    };
    if url.len() > 8192 {
        return error("Address exceeds 8 KiB".into());
    }
    let parsed = match Url::parse(&url) {
        Ok(u) => normalize_duckduckgo(u),
        Err(e) => return error(e.to_string()),
    };
    if !network::safe_url(&parsed) {
        return error("Only HTTP and HTTPS are supported".into());
    }
    let response = match network::navigate(runtime, client, parsed, counter, id) {
        Ok(r) => r,
        Err(e) => return error(e),
    };
    let code = response.code;
    let final_url = response.url;
    let cache_seconds = response.cache_seconds;
    let has_csp = response.has_csp;
    let html_document = response.html;
    let Some(html) = response.text else {
        let mut page = error("Binary resource: use Download to save it".into());
        page.url = final_url;
        page.downloadable = code.is_success();
        return page;
    };
    // AUDIT: do not interpret plain text, JSON or unknown content as HTML or JS.
    if !html_document {
        return Page {
            request_id: 0,
            url: final_url.clone(),
            title: final_url,
            body: html,
            status: format!("HTTP {code} · Text document"),
            forms: Vec::new(),
            links: Vec::new(),
            appearance: render::Appearance::default(),
            cache_seconds: 0,
            downloadable: false,
        };
    }
    if redirect_depth == 0 {
        if let Some(target) = duckduckgo_lite_redirect(&final_url, &html) {
            return fetch_page(runtime, client, target, 1, counter, id, experimental);
        }
    }
    // Parse once; share the same HTML tree across title, renderer, forms, links and JS.
    let document = match parse_bounded_document(&html) {
        Ok(document) => document,
        Err(message) => return error(message.into()),
    };
    let mut title = document_title(&document).unwrap_or_else(|| final_url.clone());
    let (mut body, appearance, mut links) = render::render_document(&document, &final_url);
    // Opt-in only: no external JS, and conservatively respect any declared CSP.
    let mut js_status = "JavaScript off".to_owned();
    if experimental && !has_csp {
        match script::run_isolated(&document, &title) {
            Ok(Some((t, b))) => {
                title = t;
                if let Some(text) = b {
                    // Only body edits invalidate the original inline link offsets.
                    body = text;
                    links.clear();
                }
                js_status = "Experimental inline JS".into();
            }
            Ok(None) => {
                js_status = "No eligible inline JS".into();
            }
            Err(_) => {
                js_status = "Inline JS blocked or failed".into();
            }
        }
    }
    let page_forms = forms::parse_document(&document, &final_url);
    let cache_seconds = if experimental || !page_forms.is_empty() || url != final_url {
        0
    } else {
        cache_seconds
    };
    Page {
        request_id: 0,
        url: final_url.clone(),
        title,
        body,
        forms: page_forms,
        links,
        appearance,
        cache_seconds,
        downloadable: false,
        status: format!("HTTP {code} · {js_status}"),
    }
}

fn duckduckgo_lite_redirect(url: &str, html: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    if parsed.host_str()? != "duckduckgo.com" {
        return None;
    }
    if !html.contains("non-JavaScript site") {
        return None;
    }
    let mut target = Url::parse("https://lite.duckduckgo.com/lite/").ok()?;
    for (key, value) in parsed.query_pairs() {
        if key == "q" {
            target.query_pairs_mut().append_pair("q", &value);
        }
    }
    Some(target.to_string())
}

fn submit_form(
    client: &reqwest::blocking::Client,
    form: forms::Form,
    selected: Option<usize>,
) -> Result<Page, String> {
    match forms::submit(client, &form, selected) {
        Ok((url, html, status, is_html)) => {
            if !is_html {
                return Ok(Page {
                    request_id: 0,
                    url: url.clone(),
                    title: url,
                    body: html,
                    status: format!("HTTP {status} · Text response"),
                    forms: Vec::new(),
                    links: Vec::new(),
                    appearance: render::Appearance::default(),
                    cache_seconds: 0,
                    downloadable: false,
                });
            }
            let document = parse_bounded_document(&html)?;
            let title = document_title(&document).unwrap_or_else(|| url.clone());
            let (body, appearance, links) = render::render_document(&document, &url);
            let forms = forms::parse_document(&document, &url);
            Ok(Page {
                request_id: 0,
                links,
                url,
                title,
                body,
                forms,
                appearance,
                cache_seconds: 0,
                downloadable: false,
                status: format!("HTTP {status} · form submitted"),
            })
        }
        Err(message) => Err(message),
    }
}

fn parse_bounded_document(html: &str) -> Result<Html, &'static str> {
    const MARKUP_LIMIT: usize = 50_000;
    // Tiny tags can expand into many heap nodes even in a bounded transfer.
    // Count potential markup before allocating the HTML tree.
    if html
        .bytes()
        .filter(|&byte| byte == b'<')
        .nth(MARKUP_LIMIT)
        .is_some()
    {
        return Err("HTML exceeds the document markup budget");
    }
    Ok(Html::parse_document(html))
}

fn document_base(doc: &Html, url: &str) -> Option<Url> {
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
fn extract_title(html: &str) -> Option<String> {
    document_title(&Html::parse_document(html))
}
fn document_title(doc: &Html) -> Option<String> {
    let title = doc
        .select(&Selector::parse("title").ok()?)
        .next()?
        .text()
        .flat_map(str::chars)
        .take(512)
        .collect::<String>();
    Some(title.trim().to_owned())
}
#[cfg(test)]
fn plain_text(html: &str) -> String {
    render::render(html).0
}

type FormSubmit = Rc<dyn Fn(forms::Form, Option<usize>)>;

fn bind_form_input<T: InputExt + WidgetBase>(
    widget: &mut T,
    state: Rc<RefCell<forms::Form>>,
    index: usize,
    default: Option<(FormSubmit, Option<usize>)>,
) {
    widget.set_trigger(CallbackTrigger::Changed);
    let model = state.clone();
    widget.set_callback(move |w| model.borrow_mut().controls[index].value = w.value());
    if let Some((submit, selected)) = default {
        widget.handle(move |w, event| {
            if event == Event::KeyDown && matches!(app::event_key(), Key::Enter | Key::KPEnter) {
                state.borrow_mut().controls[index].value = w.value();
                let form = state.borrow().clone();
                submit(form, selected);
                return true;
            }
            false
        });
    }
}

fn select_form_row(browser: &mut HoldBrowser, row: i32) {
    if row > 0 {
        browser.select(row);
        browser.make_visible(row);
    } else if browser.value() > 0 {
        browser.deselect(browser.value());
    }
}

// Render editable controls in the document area, not in a toolbar dialog.
// Widget callbacks update a per-form model; network work stays off the GUI thread.
fn render_forms(
    panel: &mut Scroll,
    forms: Vec<forms::Form>,
    viewport_width: i32,
    submit: FormSubmit,
) -> i32 {
    panel.clear();
    if forms.is_empty() {
        panel.hide();
        return 0;
    }
    panel.show();
    panel.begin();
    let x = panel.x() + 12;
    // A hidden Scroll may still report zero width until its first Flex layout.
    let width = (viewport_width - 52).clamp(120, 680);
    let label_width = (width / 3).min(180);
    let mut y = panel.y() + 8;
    for form in forms {
        // Keep the search page compact: one query field and one button, retaining
        // the original hidden fields and default filter values for submission.
        if Url::parse(&form.source)
            .ok()
            .is_some_and(|u| u.host_str() == Some("lite.duckduckgo.com"))
        {
            if let Some(index) = form.controls.iter().position(|c| {
                c.name == "q" && !c.disabled && matches!(c.kind.as_str(), "text" | "search")
            }) {
                let selected = form
                    .controls
                    .iter()
                    .position(|c| c.kind == "submit" && !c.disabled);
                let mut query = Input::new(x, y, (width - 106).max(50), 30, None);
                query.set_value(&form.controls[index].value);
                let mut search = Button::new(x + width - 100, y, 100, 30, "Search");
                let original = form.clone();
                let send = submit.clone();
                query.set_trigger(CallbackTrigger::EnterKey);
                query.set_callback(move |w| {
                    let mut f = original.clone();
                    f.controls[index].value = w.value();
                    send(f, selected);
                });
                let send = submit.clone();
                let input = query.clone();
                search.set_callback(move |_| {
                    let mut f = form.clone();
                    f.controls[index].value = input.value();
                    send(f, selected);
                });
                y += 38;
                continue;
            }
        }
        let model = Rc::new(RefCell::new(form));
        let controls = model.borrow().controls.clone();
        let first_submit = controls.iter().position(|c| c.kind == "submit");
        let default = match first_submit {
            Some(index) if !controls[index].disabled => Some((submit.clone(), Some(index))),
            Some(_) => None,
            None if controls
                .iter()
                .filter(|control| {
                    matches!(
                        control.kind.as_str(),
                        "text"
                            | "search"
                            | "url"
                            | "tel"
                            | "email"
                            | "password"
                            | "date"
                            | "month"
                            | "week"
                            | "time"
                            | "datetime-local"
                            | "number"
                    )
                })
                .count()
                <= 1 =>
            {
                Some((submit.clone(), None))
            }
            None => None,
        };
        let mut reset_buttons = Vec::new();
        let mut reset_widgets: Vec<Box<dyn FnMut()>> = Vec::new();
        let mut radios: Vec<(String, CheckButton)> = Vec::new();
        for (index, control) in controls.iter().enumerate() {
            if control.kind == "hidden" {
                continue;
            }
            let label = if control.label.is_empty() {
                control.kind.as_str()
            } else {
                &control.label
            };
            if control.kind == "reset" {
                let caption = if !control.value.is_empty() {
                    &control.value
                } else if !control.label.is_empty() && control.label != control.name {
                    &control.label
                } else {
                    "Reset"
                };
                let mut button =
                    Button::new(x + label_width, y, 130.min(width - label_width), 28, None);
                button.set_label(caption);
                if control.disabled {
                    button.deactivate();
                }
                reset_buttons.push(button);
                y += 34;
                continue;
            }
            if control.kind == "submit" {
                let caption = if !control.label.is_empty() && control.label != control.name {
                    &control.label
                } else if control.value.is_empty() {
                    "Submit"
                } else {
                    &control.value
                };
                let mut button =
                    Button::new(x + label_width, y, 130.min(width - label_width), 28, None);
                button.set_label(caption);
                if control.disabled {
                    button.deactivate();
                }
                let state = model.clone();
                let send = submit.clone();
                button.set_callback(move |_| {
                    // Release the model borrow before a modal confirmation can pump GUI events.
                    let form = state.borrow().clone();
                    send(form, Some(index));
                });
                y += 34;
                continue;
            }
            let mut frame = Frame::new(x, y, label_width - 6, 28, None);
            frame.set_label(label);
            frame.set_align(Align::Left | Align::Inside | Align::Clip);
            let wx = x + label_width;
            let ww = width - label_width;
            let state = model.clone();
            match control.kind.as_str() {
                "checkbox" | "radio" => {
                    let mut widget = CheckButton::new(wx, y, ww, 28, None);
                    widget.set_value(control.checked);
                    let mut on_reset = widget.clone();
                    let initial = control.checked;
                    reset_widgets.push(Box::new(move || on_reset.set_value(initial)));
                    if control.disabled || control.readonly {
                        widget.deactivate();
                    }
                    if control.kind == "radio" {
                        radios.push((control.name.clone(), widget.clone()));
                    } else {
                        widget.set_callback(move |w| {
                            state.borrow_mut().controls[index].checked = w.value()
                        });
                    }
                }
                "select" if control.multiple => {
                    for (option_index, option) in control.options.iter().enumerate() {
                        let mut widget = CheckButton::new(wx, y, ww, 28, None);
                        widget.set_label(&option.label);
                        let initial = control.selected_options.contains(&option_index);
                        widget.set_value(initial);
                        let mut on_reset = widget.clone();
                        reset_widgets.push(Box::new(move || on_reset.set_value(initial)));
                        if control.disabled || option.disabled {
                            widget.deactivate();
                        }
                        let state = state.clone();
                        widget.set_callback(move |w| {
                            let mut form = state.borrow_mut();
                            let options = &mut form.controls[index].selected_options;
                            options.retain(|i| *i != option_index);
                            if w.value() {
                                options.push(option_index);
                            }
                        });
                        y += 34;
                    }
                    if !control.options.is_empty() {
                        y -= 34;
                    }
                }
                "select" => {
                    // A list keeps one row per HTML option. FLTK's menu insertion
                    // interprets labels as paths or shortcuts and merges duplicates.
                    let mut widget = HoldBrowser::new(wx, y, ww, 64, None);
                    widget.set_text_size(14);
                    widget.set_format_char('\0');
                    for option in &control.options {
                        let mut label = option.label.replace(['\r', '\n', '\t'], " ");
                        if option.disabled {
                            label.push_str(" (unavailable)");
                        }
                        widget.add(&label);
                    }
                    let selected = control
                        .selected_options
                        .first()
                        .map_or(0, |i| (*i + 1) as i32);
                    select_form_row(&mut widget, selected);
                    let mut on_reset = widget.clone();
                    reset_widgets.push(Box::new(move || select_form_row(&mut on_reset, selected)));
                    if control.disabled {
                        widget.deactivate();
                    }
                    widget.set_trigger(CallbackTrigger::Changed);
                    let keyboard_state = state.clone();
                    widget.handle(move |w, event| {
                        if event != Event::KeyDown {
                            return false;
                        }
                        let key = app::event_key();
                        if !matches!(key, Key::Up | Key::Down) {
                            return false;
                        }
                        let mut form = keyboard_state.borrow_mut();
                        let c = &mut form.controls[index];
                        let current = c.selected_options.first().copied();
                        let mut enabled = c
                            .options
                            .iter()
                            .enumerate()
                            .filter(|(_, option)| !option.disabled);
                        let next = if key == Key::Up {
                            enabled
                                .rev()
                                .find(|(i, _)| current.is_none_or(|current| *i < current))
                        } else {
                            enabled.find(|(i, _)| current.is_none_or(|current| *i > current))
                        };
                        if let Some((i, _)) = next {
                            c.selected_options.clear();
                            c.selected_options.push(i);
                            select_form_row(w, (i + 1) as i32);
                        }
                        true
                    });
                    widget.set_callback(move |w| {
                        let mut form = state.borrow_mut();
                        let c = &mut form.controls[index];
                        let row = w.value();
                        if let Ok(i) = usize::try_from(row - 1) {
                            if c.options.get(i).is_some_and(|option| !option.disabled) {
                                c.selected_options.clear();
                                c.selected_options.push(i);
                                return;
                            }
                        }
                        select_form_row(
                            w,
                            c.selected_options.first().map_or(0, |i| (*i + 1) as i32),
                        );
                    });
                    y += 36;
                }
                "password" => {
                    let mut widget = SecretInput::new(wx, y, ww, 28, None);
                    widget.set_value(&control.value);
                    widget.set_readonly(control.readonly);
                    if control.disabled {
                        widget.deactivate();
                    }
                    let initial = control.value.clone();
                    let mut on_reset = widget.clone();
                    reset_widgets.push(Box::new(move || {
                        on_reset.set_value(&initial);
                    }));
                    bind_form_input(&mut widget, state, index, default.clone());
                }
                "textarea" => {
                    let mut widget = MultilineInput::new(wx, y, ww, 64, None);
                    widget.set_value(&control.value);
                    widget.set_readonly(control.readonly);
                    if control.disabled {
                        widget.deactivate();
                    }
                    let initial = control.value.clone();
                    let mut on_reset = widget.clone();
                    reset_widgets.push(Box::new(move || {
                        on_reset.set_value(&initial);
                    }));
                    bind_form_input(&mut widget, state, index, None);
                    y += 36;
                }
                "file" => {
                    let mut choose = Button::new(wx, y, ww, 28, "Choose file…");
                    let mut on_reset = choose.clone();
                    reset_widgets.push(Box::new(move || on_reset.set_label("Choose file…")));
                    if control.disabled {
                        choose.deactivate();
                    }
                    choose.set_callback(move |w| {
                        let mut picker = fltk::dialog::NativeFileChooser::new(
                            fltk::dialog::NativeFileChooserType::BrowseFile,
                        );
                        picker.show();
                        let path = picker.filename();
                        if path.is_file() {
                            w.set_label(
                                path.file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("Selected file"),
                            );
                            state.borrow_mut().controls[index].file = Some(path);
                        }
                    });
                }
                _ => {
                    let mut widget = Input::new(wx, y, ww, 28, None);
                    widget.set_value(&control.value);
                    widget.set_readonly(control.readonly);
                    if control.disabled {
                        widget.deactivate();
                    }
                    let initial = control.value.clone();
                    let mut on_reset = widget.clone();
                    reset_widgets.push(Box::new(move || {
                        on_reset.set_value(&initial);
                    }));
                    bind_form_input(&mut widget, state, index, default.clone());
                }
            }
            y += 34;
        }
        // Keep radio state synchronized across all widgets in the same named group.
        let radio_indices: Vec<_> = controls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == "radio")
            .map(|(i, _)| i)
            .collect();
        for (position, (_, widget)) in radios.iter().enumerate() {
            let mut widget = widget.clone();
            let peers = radios.clone();
            let indices = radio_indices.clone();
            let state = model.clone();
            widget.set_callback(move |w| {
                let index = indices[position];
                let mut form = state.borrow_mut();
                let name = form.controls[index].name.clone();
                for (p, (group, peer)) in peers.iter().enumerate() {
                    if p == position || (!name.is_empty() && group == &name) {
                        let checked = p == position;
                        form.controls[indices[p]].checked = checked;
                        let mut peer = peer.clone();
                        peer.set_value(checked);
                    }
                }
                w.set_value(true);
            });
        }
        if !reset_buttons.is_empty() {
            let initial = Rc::new(controls);
            let widgets = Rc::new(RefCell::new(reset_widgets));
            for mut button in reset_buttons {
                let model = model.clone();
                let initial = initial.clone();
                let widgets = widgets.clone();
                button.set_callback(move |_| {
                    model.borrow_mut().controls.clone_from(&initial);
                    for reset in widgets.borrow_mut().iter_mut() {
                        reset();
                    }
                });
            }
        }
        if first_submit.is_none() {
            let mut button = Button::new(
                x + label_width,
                y,
                130.min(width - label_width),
                28,
                "Submit",
            );
            let send = submit.clone();
            button.set_callback(move |_| {
                let form = model.borrow().clone();
                send(form, None);
            });
            y += 34;
        }
        y += 8;
    }
    panel.end();
    (y - panel.y() + 8).min(160)
}

enum Job {
    Navigate(String),
    Reload(String),
    Submit(forms::Form, Option<usize>),
    Download(String, std::path::PathBuf),
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Activity {
    Idle,
    Navigating,
    Reloading,
    Explicit,
    Restoring,
}
impl Activity {
    fn cancellable(self) -> bool {
        matches!(self, Self::Navigating | Self::Reloading)
    }

    fn blocks_navigation(self) -> bool {
        matches!(self, Self::Explicit | Self::Restoring)
    }
}

enum Delivery {
    Loaded(Page),
    Restored(Page),
    Notice(u64, String),
}

fn history_snapshot(page: &Page) -> Page {
    let mut snapshot = page.clone();
    // Session history contains document snapshots, not passwords or local upload paths.
    for form in &mut snapshot.forms {
        for control in &mut form.controls {
            if matches!(control.kind.as_str(), "password" | "file") {
                control.value.clear();
                control.file = None;
            }
        }
    }
    snapshot
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--js-worker") {
        if script::worker_main().is_err() {
            std::process::exit(1);
        }
        return;
    }
    let public_cache = args.iter().any(|arg| arg == "--public-cache");
    let experimental = args.iter().any(|arg| arg == "--experimental-js");
    let initial_address = args
        .iter()
        .filter_map(|arg| arg.to_str())
        .find(|arg| !arg.starts_with('-'))
        .unwrap_or("https://lite.duckduckgo.com/lite/")
        .to_owned();
    let app = app::App::default();
    let mut win = Window::default()
        .with_size(1050, 740)
        .with_label("Aster Browser");
    let mut column = Flex::default_fill().column();
    column.set_margin(8);
    column.set_pad(6);
    let mut toolbar = Flex::default().row();
    let mut back = Button::default().with_label("Back");
    toolbar.fixed(&back, 65);
    let mut forward = Button::default().with_label("Forward");
    toolbar.fixed(&forward, 75);
    back.deactivate();
    forward.deactivate();
    let mut reload = Button::default().with_label("Reload");
    toolbar.fixed(&reload, 70);
    reload.deactivate();
    let mut stop = Button::default().with_label("Stop");
    toolbar.fixed(&stop, 60);
    stop.deactivate();
    let mut address = Input::default();
    address.set_value(&initial_address);
    let mut go = Button::default().with_label("Go");
    toolbar.fixed(&go, 65);
    let mut download = Button::default().with_label("Download");
    toolbar.fixed(&download, 90);
    download.hide();
    toolbar.end();
    column.fixed(&toolbar, 38);
    let mut form_panel = Scroll::default();
    form_panel.end();
    form_panel.hide();
    column.fixed(&form_panel, 0);
    let mut display = TextDisplay::default();
    display.set_text_font(Font::Courier);
    display.set_text_size(15);
    display.wrap_mode(fltk::text::WrapMode::AtBounds, 0);
    display.set_color(Color::White);
    let mut status = Frame::default().with_label("Ready");
    status.set_align(Align::Left | Align::Inside);
    column.fixed(&status, 24);
    column.end();
    win.end();
    win.make_resizable(true);
    win.show();

    let mut buffer = TextBuffer::default();
    buffer.set_text("Enter a URL and press Go.");
    display.set_buffer(buffer.clone());

    let (tx, rx) = mpsc::channel::<Delivery>();
    let (wake_tx, wake_rx) = app::channel::<()>();
    let history = Rc::new(RefCell::new(history::History::<Page>::new(8)));
    let activity = Rc::new(std::cell::Cell::new(Activity::Idle));
    let displayed_id = Rc::new(std::cell::Cell::new(0u64));
    let current_url = Rc::new(RefCell::new(String::new()));
    let request_counter = std::sync::Arc::new(AtomicU64::new(0));

    // One worker and one queued request bound resource use.
    let cookies = std::sync::Arc::new(cookies::SessionCookies::default());
    let (client, async_client) = match network::create_clients(cookies.clone()) {
        Ok(clients) => clients,
        Err(e) => {
            fltk::dialog::alert_default(&format!("Network initialization failed: {e}"));
            return;
        }
    };
    // Dedicated worker runtime cancels GET I/O without interrupting an explicitly submitted POST.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            fltk::dialog::alert_default(&format!("Network runtime failed: {e}"));
            return;
        }
    };
    let (jobs, job_rx) = mpsc::sync_channel::<(u64, Job)>(1);
    let worker_tx = tx.clone();
    let worker_wake = wake_tx;
    let worker_counter = request_counter.clone();
    thread::spawn(move || {
        let mut cache = std::collections::HashMap::<String, (std::time::Instant, Page)>::new();
        while let Ok((id, job)) = job_rx.recv() {
            // Superseded queued requests are skipped. An active request still has a bounded timeout.
            // AUDIT: queued submissions/downloads are explicit user actions; do not silently discard them.
            if id < worker_counter.load(Ordering::SeqCst)
                && matches!(&job, Job::Navigate(_) | Job::Reload(_))
            {
                continue;
            }
            let fetch = |url| {
                fetch_page(
                    &runtime,
                    &async_client,
                    url,
                    0,
                    &worker_counter,
                    id,
                    experimental,
                )
            };
            let mut page = match job {
                Job::Reload(input) => {
                    cache.clear();
                    fetch(input)
                }
                Job::Navigate(input) => {
                    // Resolve once so the cache key and requested address stay identical.
                    let key = unwrap_search_redirect(&resolve_address(&input));
                    if !public_cache || !cookies.allows_cache() {
                        cache.clear();
                        fetch(key)
                    } else {
                        cache.retain(|_, (expires, _)| *expires > std::time::Instant::now());
                        if let Some((_, page)) = cache.get(&key) {
                            let mut p = page.clone();
                            p.status.push_str(" · cached");
                            p
                        } else {
                            let p = fetch(key.clone());
                            if p.cache_seconds > 0 && cookies.allows_cache() {
                                if cache.len() >= 8 {
                                    cache.clear();
                                }
                                cache.insert(
                                    key,
                                    (
                                        std::time::Instant::now()
                                            + std::time::Duration::from_secs(p.cache_seconds),
                                        p.clone(),
                                    ),
                                );
                            }
                            p
                        }
                    }
                }
                Job::Submit(form, selected) => {
                    cache.clear();
                    match submit_form(&client, form, selected) {
                        Ok(page) => page,
                        Err(error) => {
                            if worker_tx
                                .send(Delivery::Notice(
                                    id,
                                    format!("Form submission failed: {error}"),
                                ))
                                .is_err()
                            {
                                break;
                            }
                            worker_wake.send(());
                            continue;
                        }
                    }
                }
                Job::Download(url, path) => {
                    let message = match network::download(&client, &url, &path) {
                        Ok(()) => "Download saved".into(),
                        Err(e) => format!("Download failed: {e}"),
                    };
                    if worker_tx.send(Delivery::Notice(id, message)).is_err() {
                        break;
                    }
                    worker_wake.send(());
                    continue;
                }
            };
            page.request_id = id;
            if worker_tx.send(Delivery::Loaded(page)).is_err() {
                break;
            }
            worker_wake.send(());
        }
    });
    let enqueue = {
        let counter = request_counter.clone();
        let activity = activity.clone();
        let mut status = status.clone();
        let mut stop = stop.clone();
        Rc::new(RefCell::new(move |job: Job| {
            if activity.get().blocks_navigation() {
                return;
            }
            let next = match &job {
                Job::Navigate(_) => Activity::Navigating,
                Job::Reload(_) => Activity::Reloading,
                Job::Submit(..) | Job::Download(..) => Activity::Explicit,
            };
            if next == Activity::Explicit && activity.get() != Activity::Idle {
                return;
            }
            let id = counter.load(Ordering::SeqCst) + 1;
            // Only accepted jobs supersede active GETs. Workers allow a just-issued newer ID.
            if jobs.try_send((id, job)).is_err() {
                status.set_label("Network busy; try again shortly");
            } else {
                counter.store(id, Ordering::SeqCst);
                activity.set(next);
                if next.cancellable() {
                    stop.activate();
                }
                status.set_label("Loading…");
            }
        }))
    };
    {
        let activity = activity.clone();
        let counter = request_counter.clone();
        let mut status = status.clone();
        let current_url = current_url.clone();
        let mut address = address.clone();
        stop.set_callback(move |button| {
            if activity.get().cancellable() {
                // Invalidate both HTTP work and any result already queued for the GUI.
                counter.fetch_add(1, Ordering::SeqCst);
                activity.set(Activity::Idle);
                button.deactivate();
                status.set_label("Loading stopped");
                if !current_url.borrow().is_empty() {
                    address.set_value(&current_url.borrow());
                }
            }
        });
    }
    {
        let enqueue = enqueue.clone();
        let current_url = current_url.clone();
        reload.set_callback(move |_| {
            (enqueue.borrow_mut())(Job::Reload(current_url.borrow().clone()));
        });
    }
    {
        let enqueue = enqueue.clone();
        let current_url = current_url.clone();
        let activity = activity.clone();
        let displayed_id = displayed_id.clone();
        download.set_callback(move |_| {
            if activity.get() != Activity::Idle {
                return;
            }
            let page = displayed_id.get();
            let url = current_url.borrow().clone();
            let mut picker = fltk::dialog::NativeFileChooser::new(
                fltk::dialog::NativeFileChooserType::BrowseSaveFile,
            );
            picker.show();
            let path = picker.filename();
            // The modal chooser can dispatch GUI events. Keep the selected URL
            // tied to the page that opened it.
            if !path.as_os_str().is_empty() && displayed_id.get() == page {
                (enqueue.borrow_mut())(Job::Download(url, path));
            }
        });
    }
    let link_targets = Rc::new(RefCell::new(Vec::<render::Link>::new()));
    let mut styles = TextBuffer::default();
    let navigate = {
        let enqueue = enqueue.clone();
        let status = status.clone();
        move |input: String| {
            if input.len() <= 8192 {
                (enqueue.borrow_mut())(Job::Navigate(input));
            } else {
                status.clone().set_label("Address or query exceeds 8 KiB");
            }
        }
    };
    {
        let navigate = navigate.clone();
        let address = address.clone();
        go.set_callback(move |_| navigate(address.value()));
    }
    {
        let navigate = navigate.clone();
        let mut address_input = address.clone();
        let address_for_callback = address_input.clone();
        address_input.set_trigger(CallbackTrigger::EnterKey);
        address_input.set_callback(move |_| navigate(address_for_callback.value()));
    }
    // Back and Forward restore bounded session snapshots without reissuing POST requests.
    for (mut button, backward) in [(back.clone(), true), (forward.clone(), false)] {
        let history = history.clone();
        let counter = request_counter.clone();
        let tx = tx.clone();
        let wake = wake_tx;
        let activity = activity.clone();
        let mut stop = stop.clone();
        button.set_callback(move |_| {
            if activity.get().blocks_navigation() {
                return;
            }
            let snapshot = if backward {
                history.borrow_mut().back().cloned()
            } else {
                history.borrow_mut().forward().cloned()
            };
            if let Some(mut page) = snapshot {
                page.request_id = counter.fetch_add(1, Ordering::SeqCst) + 1;
                activity.set(Activity::Restoring);
                stop.deactivate();
                if tx.send(Delivery::Restored(page)).is_ok() {
                    wake.send(());
                }
            }
        });
    }
    {
        let targets = link_targets.clone();
        let navigate = navigate.clone();
        let text = buffer.clone();
        display.handle(move |display, event| {
            // FLTK handles drags and copy normally. Activate only an actual left click.
            if event != Event::Released || app::event_button() != 1 || !app::event_is_click() {
                return false;
            }
            let x = app::event_x();
            let y = app::event_y();
            let pos = display.xy_to_position(x, y, PositionType::Character);
            let targets = targets.borrow();
            let index = targets.partition_point(|link| link.bytes.end <= pos.max(0) as usize);
            let Some(link) = targets
                .get(index)
                .filter(|link| pos >= 0 && link.bytes.contains(&(pos as usize)))
            else {
                return false;
            };
            let (left, top) = display.position_to_xy(pos);
            // The position API clamps clicks in blank areas to the nearest character.
            let Some(ch) = text.char_at(pos) else {
                return false;
            };
            fltk::draw::set_font(display.text_font(), display.text_size());
            let width = fltk::draw::width(&ch.to_string()).ceil() as i32;
            if x < left || y < top || y >= top + fltk::draw::height() || x >= left + width {
                return false;
            }
            navigate(link.target.to_string());
            false
        });
    }
    navigate(initial_address);
    while app.wait() {
        if wake_rx.recv().is_some() {
            while let Ok(delivery) = rx.try_recv() {
                let (page, restored) = match delivery {
                    Delivery::Loaded(p) => (p, false),
                    Delivery::Restored(p) => (p, true),
                    Delivery::Notice(id, message) => {
                        if id == request_counter.load(Ordering::SeqCst) {
                            activity.set(Activity::Idle);
                            stop.deactivate();
                            status.set_label(&message);
                        }
                        continue;
                    }
                };
                if page.request_id != request_counter.load(Ordering::SeqCst) {
                    continue;
                }
                let completed = activity.replace(Activity::Idle);
                stop.deactivate();
                reload.activate();
                displayed_id.set(page.request_id);
                if completed == Activity::Reloading {
                    history
                        .borrow_mut()
                        .replace_current(history_snapshot(&page));
                } else if !restored {
                    history.borrow_mut().push(history_snapshot(&page));
                }
                if history.borrow().can_back() {
                    back.activate();
                } else {
                    back.deactivate();
                }
                if history.borrow().can_forward() {
                    forward.activate();
                } else {
                    forward.deactivate();
                }
                *current_url.borrow_mut() = page.url.clone();
                let send: FormSubmit = {
                    let enqueue = enqueue.clone();
                    let displayed_id = displayed_id.clone();
                    let activity = activity.clone();
                    let status = status.clone();
                    let page_id = page.request_id;
                    Rc::new(move |form, selected| {
                        // Reject submissions from a page superseded by another request.
                        if activity.get() != Activity::Idle || displayed_id.get() != page_id {
                            return;
                        }
                        if let Err(error) = forms::validate(&form, selected) {
                            let mut status = status.clone();
                            status.set_label(&error);
                            return;
                        }
                        let effective = forms::effective(&form, selected);
                        if let (Ok(source), Ok(target)) =
                            (Url::parse(&effective.source), Url::parse(&effective.action))
                        {
                            if !network::same_origin(&source, &target) {
                                let prompt = format!(
                                    "Submit form to another origin?\n{}",
                                    target.origin().ascii_serialization()
                                );
                                if fltk::dialog::choice2_default(&prompt, "Cancel", "Submit", "")
                                    != Some(1)
                                {
                                    return;
                                }
                            }
                        }
                        if activity.get() == Activity::Idle && displayed_id.get() == page_id {
                            (enqueue.borrow_mut())(Job::Submit(form, selected));
                        }
                    })
                };
                // On DuckDuckGo keep only the primary query form, not repeated filters and pagination.
                let mut visible_forms = page.forms;
                if Url::parse(&page.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .is_some_and(|h| h == "lite.duckduckgo.com")
                {
                    // AUDIT: preserve next/previous result submit-only forms.
                    visible_forms.retain(|f| {
                        f.controls.iter().any(|c| {
                            !c.disabled
                                && c.name == "q"
                                && matches!(c.kind.as_str(), "text" | "search")
                        }) || (f.controls.iter().any(|c| !c.disabled && c.kind == "submit")
                            && f.controls
                                .iter()
                                .filter(|c| !c.disabled && c.kind != "hidden")
                                .all(|c| c.kind == "submit"))
                    });
                    visible_forms.truncate(4);
                }
                let form_height = render_forms(&mut form_panel, visible_forms, column.w(), send);
                column.fixed(&form_panel, form_height);
                column.recalc();
                status.set_label(&page.status);
                address.set_value(&page.url);
                win.set_label(&format!("{} — Aster Browser", page.title));
                let fg = page.appearance.foreground.unwrap_or((0, 0, 0));
                let bg = page.appearance.background.unwrap_or((255, 255, 255));
                display.set_text_color(Color::from_rgb(fg.0, fg.1, fg.2));
                display.set_color(Color::from_rgb(bg.0, bg.1, bg.2));
                display.set_text_size(page.appearance.size.unwrap_or(15));
                if page.downloadable {
                    download.show();
                } else {
                    download.hide();
                }
                toolbar.recalc();
                let mut markers = vec![b'A'; page.body.len()];
                for link in &page.links {
                    markers[link.bytes.clone()].fill(b'B');
                }
                *link_targets.borrow_mut() = page.links;
                // Clear old text before changing the shared, byte-indexed style buffer.
                buffer.set_text("");
                styles.set_text(std::str::from_utf8(&markers).expect("ASCII style markers"));
                let normal = StyleTableEntryExt {
                    color: display.text_color(),
                    font: display.text_font(),
                    size: display.text_size(),
                    attr: TextAttr::None,
                    bgcolor: display.color(),
                };
                let dark_background = u16::from(bg.0) + u16::from(bg.1) + u16::from(bg.2) < 360;
                let link = StyleTableEntryExt {
                    color: if dark_background {
                        Color::from_rgb(150, 190, 255)
                    } else {
                        Color::from_rgb(18, 66, 152)
                    },
                    attr: TextAttr::Underline,
                    ..normal
                };
                display.set_highlight_data_ext(styles.clone(), vec![normal, link]);
                buffer.set_text(&page.body);
                buffer.unselect();
                display.scroll(0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_markup_is_rejected_before_building_a_tree() {
        assert!(parse_bounded_document(&"<p>".repeat(50_001)).is_err());
        assert!(parse_bounded_document("<p>Normal document</p>").is_ok());
    }

    #[test]
    fn duckduckgo_homepage_normalization() {
        let url = Url::parse("https://www.duckduckgo.com/?q=rust+fltk&kl=us-en").unwrap();
        assert_eq!(
            normalize_duckduckgo(url).as_str(),
            "https://lite.duckduckgo.com/lite/?q=rust+fltk&kl=us-en"
        );
        for original in [
            "https://duckduckgo.com/about",
            "https://example.org/",
            "https://duckduckgo.com/l/?uddg=x",
        ] {
            assert_eq!(
                normalize_duckduckgo(Url::parse(original).unwrap()).as_str(),
                original
            );
        }
    }
    #[test]
    fn ddg_redirect() {
        assert_eq!(
            unwrap_search_redirect(
                "https://duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.python.org%2F&rut=abc"
            ),
            "https://www.python.org/"
        );
    }
    #[test]
    fn google_redirect() {
        assert_eq!(
            unwrap_search_redirect("https://www.google.com/url?q=https%3A%2F%2Fexample.org%2F"),
            "https://example.org/"
        );
    }
    #[test]
    fn search_queries_can_contain_urls_and_punctuation() {
        let query = "how to request https://example.org/?a=1&b=é";
        let resolved = Url::parse(&resolve_address(query)).unwrap();
        assert_eq!(resolved.host_str(), Some("lite.duckduckgo.com"));
        assert_eq!(resolved.query_pairs().next().unwrap().1, query);
        assert_eq!(
            resolve_address("[::1]:8080/path"),
            "https://[::1]:8080/path"
        );
        assert_eq!(
            resolve_address("https://example.org/a b"),
            "https://example.org/a b"
        );
    }

    #[test]
    fn search_redirect_skips_invalid_candidates_and_keeps_https() {
        let first =
            "https://www.google.com/url?q=words&url=https%3A%2F%2Fexample.org%2F%3Fa%3D1%26b%3D2";
        assert_eq!(
            unwrap_search_redirect(first),
            "https://example.org/?a=1&b=2"
        );
        let downgrade = "https://www.google.com/url?q=http%3A%2F%2Fexample.org";
        assert_eq!(unwrap_search_redirect(downgrade), downgrade);
    }

    #[test]
    fn search_prefixes() {
        assert!(
            resolve_address("bing: rust language").contains("www.bing.com/search?q=rust+language")
        );
        assert!(resolve_address("google: hello").contains("google.com/search?q=hello"));
        assert!(resolve_address("hello world").contains("lite.duckduckgo.com/lite/?q=hello+world"));
    }
    #[test]
    fn title() {
        assert_eq!(
            extract_title("<title>Hi &amp; bye</title>").as_deref(),
            Some("Hi & bye")
        );
    }
    #[test]
    fn inline_links_use_visible_utf8_ranges_and_safe_base_urls() {
        let document = Html::parse_document(
            "<base href='/docs/'><style>.hide { display:none }</style><p>Go <a href='intro'>é<b>lan</b></a>.<a class=hide href='/hidden'>Gone</a><a href='https://user:secret@example.org/'>Bad</a></p>"
        );
        let (text, _, links) = render::render_document(&document, "https://example.org/");
        assert_eq!(text, "Go élan.Bad");
        assert_eq!(links.len(), 1);
        assert_eq!(&text[links[0].bytes.clone()], "élan");
        assert_eq!(&*links[0].target, "https://example.org/docs/intro");
    }
    #[test]
    fn text() {
        assert!(!plain_text(
            "<head><title>secret</title></head><p>Hello</p><script>evil()</script>"
        )
        .contains("evil"));
    }
}
