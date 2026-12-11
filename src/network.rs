use crate::cookies::SessionCookies;
use reqwest::{blocking::Client, redirect::Policy};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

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
    use reqwest::header::HeaderValue;
    #[test]
    fn downloads_publish_only_complete_files_and_never_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("download.bin");
        assert!(write_download(&b"too large"[..], &path, 3).is_err());
        assert!(!path.exists());
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("interrupted"))
            }
        }
        assert!(write_download(std::io::Read::chain(&b"partial"[..], Broken), &path, 100).is_err());
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);

        write_download(&b"first"[..], &path, 5).unwrap();
        assert!(write_download(&b"second"[..], &path, 6).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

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
}

fn content_type(headers: &reqwest::header::HeaderMap) -> Option<mime::Mime> {
    let mut values = headers.get_all(reqwest::header::CONTENT_TYPE).iter();
    let value = values.next()?;
    // Ambiguous or invalid metadata cannot opt a response into HTML and scripting.
    if values.next().is_some() {
        return None;
    }
    value.to_str().ok()?.parse().ok()
}

fn is_html_type(mime: &mime::Mime) -> bool {
    matches!(mime.essence_str(), "text/html" | "application/xhtml+xml")
}

fn is_text_type(mime: &mime::Mime) -> bool {
    mime.type_() == mime::TEXT
        || is_html_type(mime)
        || matches!(mime.essence_str(), "application/json" | "application/xml")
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
        && content_type(response.headers())
            .as_ref()
            .is_none_or(is_text_type)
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
    write_download(&mut response, path, LIMIT)
}

fn write_download(
    mut source: impl std::io::Read,
    path: &std::path::Path,
    limit: u64,
) -> Result<(), String> {
    use std::io::Write;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    // Stage beside the destination so a failed transfer never publishes partial bytes.
    // Persist without clobbering even if another process creates the destination later.
    let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    let mut buffer = [0u8; 16 * 1024];
    let mut remaining = limit;
    loop {
        let size = source.read(&mut buffer).map_err(|e| e.to_string())?;
        if size == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(size as u64)
            .ok_or("Download exceeds 64 MiB")?;
        staged
            .write_all(&buffer[..size])
            .map_err(|e| e.to_string())?;
    }
    staged.flush().map_err(|e| e.to_string())?;
    staged
        .persist_noclobber(path)
        .map_err(|e| e.error.to_string())?;
    Ok(())
}

// AUDIT: only HTML media types receive a document parser.
pub fn is_html(response: &reqwest::blocking::Response) -> bool {
    content_type(response.headers())
        .as_ref()
        .is_some_and(is_html_type)
}
// Bound bytes before decoding; use HTTP charset and BOM rather than UTF-8 alone.
pub fn read_document(mut response: reqwest::blocking::Response) -> Result<String, String> {
    use std::io::Read;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_DOCUMENT_BYTES as u64)
    {
        return Err("Response exceeds 8 MiB safety limit".into());
    }
    let mime = content_type(response.headers());
    let mut bytes = Vec::new();
    (&mut response)
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err("Response exceeds 8 MiB safety limit".into());
    }
    if mime.is_none() && !plausibly_text(&bytes) {
        return Err("Form response is not a supported text document".into());
    }
    decode_bytes(&bytes, mime.as_ref())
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
// Dropping the selected HTTP future cancels an in-flight response body read.
pub fn navigate(
    runtime: &tokio::runtime::Runtime,
    client: &reqwest::Client,
    url: Url,
    generation: &std::sync::atomic::AtomicU64,
    id: u64,
) -> Result<Navigation, String> {
    use std::sync::atomic::Ordering;
    runtime.block_on(async {
        if generation.load(Ordering::SeqCst) > id {
            return Err("Navigation cancelled".into());
        }
        let cancelled = async {
            while generation.load(Ordering::SeqCst) <= id {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let client = client.clone();
        let mut request = tokio::spawn(async move {
            let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
            let url = response.url().to_string();
            let code = response.status();
            let headers = response.headers();
            let cache_seconds = cache_seconds(headers, response.url(), code.is_success());
            let has_csp = headers.contains_key("content-security-policy");
            let mime = content_type(headers);
            let html = mime.as_ref().is_some_and(is_html_type);
            let text = if !is_attachment(headers) && mime.as_ref().is_none_or(is_text_type) {
                if response
                    .content_length()
                    .is_some_and(|n| n > MAX_DOCUMENT_BYTES as u64)
                {
                    return Err("Response exceeds 8 MiB safety limit".into());
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                    if chunk.len() > MAX_DOCUMENT_BYTES - bytes.len() {
                        return Err("Response exceeds 8 MiB safety limit".into());
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if mime.is_none() && !plausibly_text(&bytes) {
                    None
                } else {
                    Some(decode_bytes(&bytes, mime.as_ref())?)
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
        // Joining the cancelled task keeps the current-thread runtime alive long
        // enough for the connection to observe the dropped request.
        tokio::select! {
            biased;
            () = cancelled => {
                request.abort();
                let _ = request.await;
                Err("Navigation cancelled".into())
            }
            result = &mut request => result.map_err(|error| error.to_string())?,
        }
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

pub fn decode_bytes(bytes: &[u8], mime: Option<&mime::Mime>) -> Result<String, String> {
    let declared = mime
        .and_then(|mime| mime.get_param(mime::CHARSET))
        .and_then(|charset| encoding_rs::Encoding::for_label(charset.as_str().as_bytes()));
    let (encoding, skip) = encoding_rs::Encoding::for_bom(bytes)
        .unwrap_or((declared.unwrap_or(encoding_rs::UTF_8), 0));
    // Strip exactly one leading BOM. Limit the decoded bytes as they are written,
    // since both legacy encodings and replacement characters can expand the transfer.
    let mut source = &bytes[skip..];
    let mut decoded = String::with_capacity(source.len().min(MAX_DOCUMENT_BYTES));
    const OVER_LIMIT: &str = "Decoded document exceeds 8 MiB safety limit";
    if encoding == encoding_rs::UTF_8 {
        // Iterate over invalid sequences once. No intermediate replacement string
        // needs to grow to several times the size of the original transfer.
        for chunk in source.utf8_chunks() {
            let extra = if chunk.invalid().is_empty() { 0 } else { 3 };
            let end = decoded.len() + chunk.valid().len() + extra;
            if end > MAX_DOCUMENT_BYTES {
                return Err(OVER_LIMIT.into());
            }
            if end > decoded.capacity() {
                decoded.reserve_exact(
                    decoded
                        .capacity()
                        .saturating_mul(2)
                        .max(end)
                        .min(MAX_DOCUMENT_BYTES)
                        - decoded.len(),
                );
            }
            decoded.push_str(chunk.valid());
            if extra != 0 {
                decoded.push('\u{fffd}');
            }
        }
    } else {
        let mut decoder = encoding.new_decoder_without_bom_handling();
        loop {
            let (result, consumed, _) = decoder.decode_to_string(source, &mut decoded, true);
            if result == encoding_rs::CoderResult::InputEmpty {
                break;
            }
            if decoded.capacity() >= MAX_DOCUMENT_BYTES {
                return Err(OVER_LIMIT.into());
            }
            let grown = decoded
                .capacity()
                .saturating_mul(2)
                .clamp(8, MAX_DOCUMENT_BYTES);
            decoded.reserve_exact(grown - decoded.len());
            source = &source[consumed..];
        }
    }
    let nuls = decoded.as_bytes().iter().filter(|&&b| b == 0).count();
    if decoded.len() + 2 * nuls > MAX_DOCUMENT_BYTES {
        return Err(OVER_LIMIT.into());
    }
    Ok(if nuls == 0 {
        decoded
    } else {
        decoded.replace('\0', "\u{fffd}")
    })
}

#[cfg(test)]
mod encoding_tests {
    use super::*;
    use reqwest::header::HeaderValue;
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
        let mime: mime::Mime = "text/plain; charset=windows-1252".parse().unwrap();
        assert_eq!(
            decode_bytes(&[0x63, 0x61, 0x66, 0xe9], Some(&mime)).unwrap(),
            "café"
        );
        assert_eq!(decode_bytes(b"\xef\xbb\xbfA", Some(&mime)).unwrap(), "A");
        assert_eq!(
            decode_bytes(b"\xef\xbb\xbf\xef\xbb\xbfA", None).unwrap(),
            "\u{feff}A"
        );
        assert_eq!(decode_bytes(b"a\0b", None).unwrap(), "a\u{fffd}b");
        assert!(decode_bytes(&vec![0xff; MAX_DOCUMENT_BYTES / 2], None).is_err());
    }

    #[test]
    fn ambiguous_content_type_cannot_activate_html() {
        use reqwest::header::{HeaderMap, CONTENT_TYPE};
        let mut headers = HeaderMap::new();
        headers.append(CONTENT_TYPE, HeaderValue::from_static("text/html"));
        assert!(content_type(&headers).as_ref().is_some_and(is_html_type));
        headers.append(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        assert!(content_type(&headers).is_none());
    }
}
