use reqwest::{blocking::Client, redirect::Policy};
use std::time::Duration;
use url::Url;

pub fn safe_url(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
        && url.username().is_empty() && url.password().is_none()
}
pub fn same_origin(a: &Url, b: &Url) -> bool { a.origin() == b.origin() }
fn redirect_allowed(target: &Url, previous: &[Url]) -> bool {
    safe_url(target)
        && !(target.scheme() == "http" && previous.iter().any(|u| u.scheme() == "https"))
        && previous.len() < 10
}

pub fn create_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(Policy::custom(|attempt| {
            // Do not forward a request body through a cross-origin 307/308 redirect.
            let preserves_body = matches!(attempt.status().as_u16(), 307 | 308);
            let cross_origin = attempt.previous().last().is_some_and(|u| !same_origin(u, attempt.url()));
            if redirect_allowed(attempt.url(), attempt.previous()) && !(preserves_body && cross_origin) {
                attempt.follow()
            } else {
                attempt.error("Unsafe redirect or redirect limit exceeded")
            }
        }))
        .referer(false)
        .user_agent("Mozilla/5.0 (compatible; AsterBrowser/0.2)")
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redirect_policy() {
        let secure = Url::parse("https://example.org/").unwrap();
        let plain = Url::parse("http://example.org/").unwrap();
        assert!(!redirect_allowed(&plain, &[secure.clone()]));
        assert!(redirect_allowed(&secure, &[plain]));
        assert!(!redirect_allowed(&secure, &vec![secure.clone(); 10]));
    }
}

pub fn text_content(response: &reqwest::blocking::Response) -> bool {
    response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
        .map(|s| {
            let kind=s.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            kind.starts_with("text/") || matches!(kind.as_str(),"application/xhtml+xml"|"application/json"|"application/xml")
        }).unwrap_or(true)
}
// Only cache explicitly public responses, with no query, cookies or Vary header.
pub fn cache_seconds(response: &reqwest::blocking::Response) -> u64 {
    use reqwest::header::{CACHE_CONTROL, SET_COOKIE, VARY, AGE};
    if !response.status().is_success() || response.url().query().is_some()
        || response.headers().contains_key(SET_COOKIE) || response.headers().contains_key(VARY) { return 0; }
    let c=response.headers().get(CACHE_CONTROL).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let terms:Vec<_>=c.split(',').map(str::trim).collect();
    if !terms.contains(&"public") || terms.iter().any(|t| t.starts_with("private") || t.starts_with("no-store") || t.starts_with("no-cache")) { return 0; }
    let age=response.headers().get(AGE).and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok()).unwrap_or(0);
    terms.iter().find_map(|t| t.strip_prefix("max-age=").and_then(|v|v.parse::<u64>().ok())).unwrap_or(0).saturating_sub(age).min(60)
}
pub fn download(client: &Client, url: &str, path: &std::path::Path) -> Result<(),String> {
    use std::io::{Read, Write};
    const LIMIT:u64=64*1024*1024;
    let target=Url::parse(url).map_err(|e|e.to_string())?;
    if !safe_url(&target) { return Err("Unsafe download URL".into()); }
    let mut response=client.get(target).send().map_err(|e|e.to_string())?.error_for_status().map_err(|e|e.to_string())?;
    if response.content_length().is_some_and(|n|n>LIMIT) { return Err("Download exceeds 64 MiB".into()); }
    // Never silently overwrite an existing local file.
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e|e.to_string())?;
    let result=(|| {
        let mut limited=(&mut response).take(LIMIT+1);
        let mut buffer=[0u8;16384];
        let mut written=0u64;
        loop {
            let n=limited.read(&mut buffer).map_err(|e|e.to_string())?;
            if n==0 { break; }
            written+=n as u64;
            if written>LIMIT { return Err("Download exceeds 64 MiB".into()); }
            file.write_all(&buffer[..n]).map_err(|e|e.to_string())?;
        }
        file.flush().map_err(|e|e.to_string())
    })();
    drop(file);
    if result.is_err() { let _=std::fs::remove_file(path); }
    result
}

// AUDIT: only HTML media types receive a document parser.
pub fn is_html(response: &reqwest::blocking::Response) -> bool {
    response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v|v.to_str().ok())
        .map(|s|matches!(s.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str(),"text/html"|"application/xhtml+xml"))
        .unwrap_or(false)
}
// Bound bytes before decoding; use HTTP charset and BOM rather than UTF-8 alone.
pub fn read_document(mut response: reqwest::blocking::Response) -> Result<String,String> {
    use std::io::Read;
    const MAX:usize=8*1024*1024;
    if response.content_length().is_some_and(|n|n>MAX as u64){return Err("Response exceeds 8 MiB safety limit".into());}
    let encoding=response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v|v.to_str().ok())
        .and_then(|v|v.split(';').skip(1).find_map(|p|{let (key,value)=p.trim().split_once('=')?;if key.trim().eq_ignore_ascii_case("charset"){encoding_rs::Encoding::for_label(value.trim().trim_matches('"').trim_matches('\'').as_bytes())}else{None}}));
    let mut bytes=Vec::new();
    (&mut response).take(MAX as u64+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
    if bytes.len()>MAX{return Err("Response exceeds 8 MiB safety limit".into());}
    let (encoding,skip)=encoding_rs::Encoding::for_bom(&bytes).unwrap_or((encoding.unwrap_or(encoding_rs::UTF_8),0));
    let (decoded,_,_)=encoding.decode(&bytes[skip..]);
    Ok(decoded.replace('\0',"\u{fffd}"))
}
