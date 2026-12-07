//! Session cookies shared by navigation and explicit requests.
use cookie_store::{Cookie, CookieDomain, CookieStore as Store};
use reqwest::{cookie::CookieStore, header::HeaderValue};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use url::Url;

const MAX_COOKIE_BYTES: usize = 4096;
const MAX_SESSION_COOKIES: usize = 1024;
const MAX_REQUEST_BYTES: usize = 8192;

#[derive(Default)]
struct CookieJar {
    store: Store,
    count: usize,
}

impl CookieJar {
    fn insert(&mut self, mut cookie: Cookie<'static>, url: &Url, limit: usize) {
        if let CookieDomain::Suffix(domain) = &cookie.domain {
            if psl::domain_str(domain).is_none() {
                if !cookie.domain.host_is_identical(url) {
                    return;
                }
                // A cookie set by an exact public-suffix host stays host-only.
                let Ok(host) = CookieDomain::host_only(url) else {
                    return;
                };
                cookie.domain = host;
            }
        }
        let secure = cookie.secure() == Some(true);
        let host_prefix = cookie
            .name()
            .get(..7)
            .is_some_and(|s| s.eq_ignore_ascii_case("__Host-"));
        let secure_prefix = cookie
            .name()
            .get(..9)
            .is_some_and(|s| s.eq_ignore_ascii_case("__Secure-"));
        if (secure && url.scheme() != "https") || (!secure && (host_prefix || secure_prefix)) {
            return;
        }
        if host_prefix && (cookie.domain().is_some() || cookie.path() != Some("/")) {
            return;
        }

        let Some(domain) = cookie.domain.as_cow() else {
            return;
        };
        let existing = self.store.get_any(&domain, &cookie.path, cookie.name());
        // An insecure cookie cannot shadow a secure one by choosing a more
        // specific path or a domain that overlaps its scope.
        if url.scheme() != "https"
            && self
                .store
                .iter_unexpired()
                .any(|old| secure_overlap(old, &domain, &cookie))
        {
            return;
        }
        if existing.is_none() && self.count == limit {
            // Reclaim expired entries before refusing growth. Updates and deletions
            // of existing entries still work when the jar is at capacity.
            let expired: Vec<_> = self
                .store
                .iter_any()
                .filter(|item| item.is_expired())
                .map(|item| {
                    (
                        String::from(&item.domain),
                        String::from(&item.path),
                        item.name().to_owned(),
                    )
                })
                .collect();
            for (domain, path, name) in expired {
                self.store.remove(&domain, &path, &name);
                self.count -= 1;
            }
            if self.count == limit {
                return;
            }
        }
        if matches!(
            self.store.insert(cookie, url),
            Ok(cookie_store::StoreAction::Inserted)
        ) {
            self.count += 1;
        }
    }
}

fn secure_overlap(old: &Cookie<'_>, domain: &str, new: &Cookie<'_>) -> bool {
    if old.secure() != Some(true) || old.name() != new.name() {
        return false;
    }
    let Some(old_domain) = old.domain.as_cow() else {
        return false;
    };
    let within = |host: &str, suffix: &str| {
        host == suffix
            || host
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
    };
    let matching_path = *new.path == *old.path
        || new
            .path
            .strip_prefix(&*old.path)
            .is_some_and(|tail| old.path.ends_with('/') || tail.starts_with('/'));
    matching_path && (within(domain, &old_domain) || within(&old_domain, domain))
}

#[derive(Default)]
pub struct SessionCookies {
    jar: Mutex<CookieJar>,
    observed: AtomicBool,
}

impl SessionCookies {
    pub fn allows_cache(&self) -> bool {
        !self.observed.load(Ordering::Relaxed)
    }
}

impl CookieStore for SessionCookies {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let mut jar = self.jar.lock().expect("cookie jar lock");
        for header in headers {
            // Intermediate redirect headers also invalidate the anonymous cache.
            self.observed.store(true, Ordering::Relaxed);
            if header.as_bytes().len() > MAX_COOKIE_BYTES {
                continue;
            }
            if let Some(cookie) = header
                .to_str()
                .ok()
                .and_then(|value| Cookie::parse(value, url).ok())
            {
                jar.insert(cookie.into_owned(), url, MAX_SESSION_COOKIES);
            }
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let jar = self.jar.lock().expect("cookie jar lock");
        let mut header = String::new();
        for cookie in jar.store.matches(url) {
            // The underlying store treats plaintext loopback as secure. Aster's
            // transport policy sends Secure cookies only over HTTPS.
            if cookie.secure() == Some(true) && url.scheme() != "https" {
                continue;
            }
            let (name, value) = (cookie.name(), cookie.value());
            if header.len() + name.len() + value.len() + 3 > MAX_REQUEST_BYTES {
                break;
            }
            if !header.is_empty() {
                header.push_str("; ");
            }
            header.push_str(name);
            header.push('=');
            header.push_str(value);
        }
        (!header.is_empty())
            .then(|| HeaderValue::from_str(&header).ok())
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_rejects_public_suffix_and_insecure_cookie_updates() {
        let jar = SessionCookies::default();
        let secure = Url::parse("https://shop.example.co.uk/").unwrap();
        let plain = Url::parse("http://shop.example.co.uk/").unwrap();
        assert!(jar.allows_cache());
        jar.set_cookies(
            &mut [
                HeaderValue::from_static("broad=bad; Domain=co.uk"),
                HeaderValue::from_static("__Host-bad=bad; Secure; Domain=example.co.uk; Path=/"),
                HeaderValue::from_static("session=yes; Secure"),
            ]
            .iter(),
            &secure,
        );
        jar.set_cookies(
            &mut [
                HeaderValue::from_static("session=no"),
                HeaderValue::from_static("session=no; Path=/nested"),
                HeaderValue::from_static("other=no; Secure"),
            ]
            .iter(),
            &plain,
        );
        assert!(!jar.allows_cache());
        assert_eq!(
            jar.cookies(&secure.join("/nested").unwrap()).unwrap(),
            "session=yes"
        );
        assert!(jar.cookies(&plain).is_none());
    }

    #[test]
    fn secure_cookie_is_not_sent_over_plaintext_loopback() {
        let jar = SessionCookies::default();
        let https = Url::parse("https://localhost/").unwrap();
        let http = Url::parse("http://localhost/").unwrap();
        jar.set_cookies(
            &mut std::iter::once(&HeaderValue::from_static("s=private; Secure")),
            &https,
        );
        assert_eq!(jar.cookies(&https).unwrap(), "s=private");
        assert!(jar.cookies(&http).is_none());
    }

    #[test]
    fn existing_entries_remain_updatable_at_capacity() {
        let url = Url::parse("https://example.org/").unwrap();
        let mut jar = CookieJar::default();
        for raw in ["a=one", "b=two", "a=next"] {
            jar.insert(Cookie::parse(raw, &url).unwrap().into_owned(), &url, 1);
        }
        assert_eq!(jar.count, 1);
        assert_eq!(
            jar.store.get_request_values(&url).collect::<Vec<_>>(),
            [("a", "next")]
        );

        for raw in ["a=gone; Max-Age=0", "b=new"] {
            jar.insert(Cookie::parse(raw, &url).unwrap().into_owned(), &url, 1);
        }
        assert_eq!(jar.count, 1);
        assert_eq!(
            jar.store.get_request_values(&url).collect::<Vec<_>>(),
            [("b", "new")]
        );
    }
}
