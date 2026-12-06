use reqwest::{
    blocking::Client,
    cookie::{CookieStore, Jar},
    header::HeaderValue,
    redirect::Policy,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use url::Url;

const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; AsterBrowser/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

pub fn safe_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}
pub fn same_origin(a: &Url, b: &Url) -> bool {
    a.origin() == b.origin()
}
fn redirect_allowed(target: &Url, previous: &[Url]) -> bool {
    safe_url(target)
        && !(target.scheme() == "http" && previous.iter().any(|u| u.scheme() == "https"))
        && previous.len() < 10
}

fn repeats_request(target: &Url, previous: &[Url]) -> bool {
    // Fragments are local to the browser and never distinguish HTTP requests.
    previous
        .iter()
        .any(|url| url.as_str().split('#').next() == target.as_str().split('#').next())
}

fn policy(may_send_body: bool) -> Policy {
    Policy::custom(move |attempt| {
        let status = attempt.status().as_u16();
        let previous = attempt.previous();
        let target = attempt.url();
        let cross_origin = previous.last().is_some_and(|u| !same_origin(u, target));
        // Permit the first POST/redirect/GET step to revisit the original URL.
        let may_change_method = may_send_body && previous.len() == 1 && matches!(status, 301..=303);
        if redirect_allowed(target, previous)
            && (may_change_method || !repeats_request(target, previous))
            && !(may_send_body && matches!(status, 307 | 308) && cross_origin)
        {
            attempt.follow()
        } else {
            attempt.error("Unsafe redirect or redirect limit exceeded")
        }
    })
}
#[derive(Default)]
pub struct SessionCookies {
    jar: Jar,
    observed: AtomicBool,
}

impl SessionCookies {
    pub fn allows_cache(&self) -> bool {
        !self.observed.load(Ordering::Relaxed)
    }
}

impl CookieStore for SessionCookies {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        // Set-Cookie on intermediate redirects also invalidates anonymous cached pages.
        let mut headers = headers.peekable();
        if headers.peek().is_some() {
            self.observed.store(true, Ordering::Relaxed);
            self.jar.set_cookies(&mut headers, url);
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        self.jar.cookies(url)
    }
}

fn blocking_with_jar(jar: Arc<SessionCookies>) -> Result<Client, reqwest::Error> {
    Client::builder()
        .cookie_provider(jar)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(policy(true))
        .referer(false)
        .user_agent(USER_AGENT)
        .build()
}

#[cfg(test)]
pub fn create_client() -> Result<Client, reqwest::Error> {
    blocking_with_jar(Arc::new(SessionCookies::default()))
}
pub fn create_clients(
    jar: Arc<SessionCookies>,
) -> Result<(Client, reqwest::Client), reqwest::Error> {
    let blocking = blocking_with_jar(jar.clone())?;
    let asynchronous = reqwest::Client::builder()
        .cookie_provider(jar)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(policy(false))
        .referer(false)
        .user_agent(USER_AGENT)
        .build()?;
    Ok((blocking, asynchronous))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redirect_policy() {
        let secure = Url::parse("https://example.org/").unwrap();
        let plain = Url::parse("http://example.org/").unwrap();
        assert!(!redirect_allowed(&plain, std::slice::from_ref(&secure)));
        assert!(redirect_allowed(&secure, &[plain]));
        let other = Url::parse("https://other.example/").unwrap();
        assert!(!redirect_allowed(&secure, &vec![other; 10]));
        let fragment = Url::parse("https://example.org/#fragment").unwrap();
        assert!(repeats_request(&fragment, &[secure]));
    }

    #[test]
    fn all_cache_control_lines_are_checked() {
        use reqwest::header::{HeaderMap, CACHE_CONTROL};
        let url = Url::parse("https://example.org/").unwrap();
        let mut headers = HeaderMap::new();
        headers.append(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=100"),
        );
        assert_eq!(cache_seconds(&headers, &url, true), 60);
        headers.append(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        assert_eq!(cache_seconds(&headers, &url, true), 0);
        headers.remove(CACHE_CONTROL);
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=100, max-age=0"),
        );
        assert_eq!(cache_seconds(&headers, &url, true), 0);
    }

    #[test]
    fn cookie_observation_disables_anonymous_cache() {
        let jar = SessionCookies::default();
        let url = Url::parse("https://example.org/").unwrap();
        assert!(jar.allows_cache());
        let header = HeaderValue::from_static("session=present; Secure");
        jar.set_cookies(&mut std::iter::once(&header), &url);
        assert!(!jar.allows_cache());
        assert_eq!(jar.cookies(&url).unwrap(), "session=present");
    }
}

fn content_type(headers: &reqwest::header::HeaderMap) -> &str {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_html_type(mime: &str) -> bool {
    matches!(mime, "text/html" | "application/xhtml+xml")
}

fn is_text_type(mime: &str) -> bool {
    mime.is_empty()
        || mime.starts_with("text/")
        || is_html_type(mime)
        || matches!(mime, "application/json" | "application/xml")
}

fn is_attachment(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get_all(reqwest::header::CONTENT_DISPOSITION)
        .iter()
        .any(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.split(';').next())
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("attachment"))
        })
}

pub fn text_content(response: &reqwest::blocking::Response) -> bool {
    !is_attachment(response.headers())
        && is_text_type(&media_type(content_type(response.headers())))
}

// Only cache explicitly public responses, with no query, cookies or Vary header.
fn cache_seconds(headers: &reqwest::header::HeaderMap, url: &Url, success: bool) -> u64 {
    use reqwest::header::{AGE, CACHE_CONTROL, SET_COOKIE, VARY};
    if !success
        || url.query().is_some()
        || headers.contains_key(SET_COOKIE)
        || headers.contains_key(VARY)
    {
        return 0;
    }
    let mut public = false;
    let mut max_age = None;
    for value in headers.get_all(CACHE_CONTROL) {
        let Ok(value) = value.to_str() else { return 0 };
        for term in value.split(',') {
            let (directive, argument) = term.trim().split_once('=').unwrap_or((term.trim(), ""));
            match directive.trim().to_ascii_lowercase().as_str() {
                "private" | "no-store" | "no-cache" => return 0,
                "public" if argument.is_empty() => public = true,
                "max-age" => {
                    let Ok(age) = argument.trim().trim_matches('"').parse::<u64>() else {
                        return 0;
                    };
                    if max_age.replace(age).is_some() {
                        return 0;
                    }
                }
                _ => {}
            }
        }
    }
    if !public {
        return 0;
    }
    let mut ages = headers.get_all(AGE).iter();
    let age = match ages.next() {
        None => 0,
        Some(value) => {
            let Some(age) = value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
            else {
                return 0;
            };
            if ages.next().is_some() {
                return 0;
            }
            age
        }
    };
    max_age.unwrap_or(0).saturating_sub(age).min(60)
}
pub fn download(client: &Client, url: &str, path: &std::path::Path) -> Result<(), String> {
    use std::io::{Read, Write};
    const LIMIT: u64 = 64 * 1024 * 1024;
    let target = Url::parse(url).map_err(|e| e.to_string())?;
    if !safe_url(&target) {
        return Err("Unsafe download URL".into());
    }
    let mut response = client
        .get(target)
        .send()
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    if response.content_length().is_some_and(|n| n > LIMIT) {
        return Err("Download exceeds 64 MiB".into());
    }
    // Never silently overwrite an existing local file.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut limited = (&mut response).take(LIMIT + 1);
        let mut buffer = [0u8; 16384];
        let mut written = 0u64;
        loop {
            let n = limited.read(&mut buffer).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > LIMIT {
                return Err("Download exceeds 64 MiB".into());
            }
            file.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        }
        file.flush().map_err(|e| e.to_string())
    })();
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

// AUDIT: only HTML media types receive a document parser.
pub fn is_html(response: &reqwest::blocking::Response) -> bool {
    is_html_type(&media_type(content_type(response.headers())))
}
// Bound bytes before decoding; use HTTP charset and BOM rather than UTF-8 alone.
pub fn read_document(mut response: reqwest::blocking::Response) -> Result<String, String> {
    use std::io::Read;
    const MAX: usize = 8 * 1024 * 1024;
    if response.content_length().is_some_and(|n| n > MAX as u64) {
        return Err("Response exceeds 8 MiB safety limit".into());
    }
    let content_type = content_type(response.headers()).to_owned();
    let mut bytes = Vec::new();
    (&mut response)
        .take(MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX {
        return Err("Response exceeds 8 MiB safety limit".into());
    }
    Ok(decode_bytes(&bytes, &content_type))
}

pub struct Navigation {
    pub url: String,
    pub code: reqwest::StatusCode,
    pub cache_seconds: u64,
    pub has_csp: bool,
    pub html: bool,
    pub text: Option<String>,
}
// A cancellable GET is isolated from explicit POSTs and downloads.
// Aborting the Tokio task drops the HTTP future, including an in-flight body read.
pub fn navigate(
    runtime: &tokio::runtime::Runtime,
    client: &reqwest::Client,
    url: Url,
    generation: &std::sync::atomic::AtomicU64,
    id: u64,
) -> Result<Navigation, String> {
    use std::sync::atomic::Ordering;
    const MAX: usize = 8 * 1024 * 1024;
    let client = client.clone();
    runtime.block_on(async {
        if generation.load(Ordering::SeqCst) > id {
            return Err("Navigation cancelled".into());
        }
        let task = tokio::spawn(async move {
            let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
            let url = response.url().to_string();
            let code = response.status();
            let headers = response.headers();
            let cache_seconds = cache_seconds(headers, response.url(), code.is_success());
            let has_csp = headers.contains_key("content-security-policy");
            let content_type = content_type(headers).to_owned();
            let mime = media_type(&content_type);
            let html = is_html_type(&mime);
            let text = if !is_attachment(headers) && is_text_type(&mime) {
                if response.content_length().is_some_and(|n| n > MAX as u64) {
                    return Err("Response exceeds 8 MiB safety limit".into());
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                    if chunk.len() > MAX - bytes.len() {
                        return Err("Response exceeds 8 MiB safety limit".into());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                // Missing Content-Type never opts into HTML. Identify clearly binary
                // unlabelled bytes so they can still be saved from the Download button.
                if mime.is_empty() && !plausibly_text(&bytes) {
                    None
                } else {
                    Some(decode_bytes(&bytes, &content_type))
                }
            } else {
                None
            };
            Ok(Navigation {
                url,
                code,
                cache_seconds,
                has_csp,
                html,
                text,
            })
        });
        while !task.is_finished() {
            if generation.load(Ordering::SeqCst) > id {
                task.abort();
                let _ = task.await;
                return Err("Navigation cancelled".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        task.await.map_err(|e| e.to_string())?
    })
}
fn plausibly_text(bytes: &[u8]) -> bool {
    if encoding_rs::Encoding::for_bom(bytes).is_some() {
        return true;
    }
    !bytes
        .iter()
        .any(|&byte| matches!(byte, 0x00..=0x08 | 0x0e..=0x1a | 0x1c..=0x1f))
        && std::str::from_utf8(bytes).is_ok()
}

fn decode_bytes(bytes: &[u8], content_type: &str) -> String {
    let encoding = content_type.split(';').skip(1).find_map(|p| {
        let (key, value) = p.trim().split_once('=')?;
        if key.trim().eq_ignore_ascii_case("charset") {
            encoding_rs::Encoding::for_label(
                value.trim().trim_matches('"').trim_matches('\'').as_bytes(),
            )
        } else {
            None
        }
    });
    let (encoding, skip) = encoding_rs::Encoding::for_bom(bytes)
        .unwrap_or((encoding.unwrap_or(encoding_rs::UTF_8), 0));
    let (decoded, _, _) = encoding.decode(&bytes[skip..]);
    decoded.replace('\0', "\u{fffd}")
}

#[cfg(test)]
mod encoding_tests {
    use super::*;
    #[test]
    fn explicit_attachments_and_unknown_binary_content() {
        use reqwest::header::{HeaderMap, CONTENT_DISPOSITION};
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_DISPOSITION,
            HeaderValue::from_static("Attachment; filename=test.html"),
        );
        assert!(is_attachment(&headers));
        assert!(!plausibly_text(b"%PDF\0"));
        assert!(plausibly_text("Hello, café".as_bytes()));
    }

    #[test]
    fn declared_charset_and_bom() {
        assert_eq!(
            decode_bytes(
                &[0x63, 0x61, 0x66, 0xe9],
                "text/plain; charset=windows-1252"
            ),
            "café"
        );
        assert_eq!(
            decode_bytes(
                &[0xef, 0xbb, 0xbf, 0x41],
                "text/plain; charset=windows-1252"
            ),
            "A"
        );
        assert_eq!(decode_bytes(b"a\0b", "text/plain"), "a\u{fffd}b");
    }
}
