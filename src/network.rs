use reqwest::{blocking::Client, redirect::Policy};
use std::time::Duration;
use url::Url;

fn redirect_allowed(target: &Url, previous: &[Url]) -> bool {
    matches!(target.scheme(), "http" | "https")
        && !(target.scheme() == "http" && previous.iter().any(|u| u.scheme() == "https"))
        && previous.len() < 10
}

pub fn create_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(Policy::custom(|attempt| {
            if redirect_allowed(attempt.url(), attempt.previous()) {
                attempt.follow()
            } else {
                attempt.error("Unsafe redirect or redirect limit exceeded")
            }
        }))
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
