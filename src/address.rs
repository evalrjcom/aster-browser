use crate::network;
use base64::Engine as _;
use url::Url;

pub fn unwrap_search_redirect(input: &str) -> String {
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
