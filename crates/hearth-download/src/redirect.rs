//! Redirect rules for download clients.

use reqwest::Url;
use reqwest::redirect::Policy;

/// The same limit as reqwest's default policy.
const MAX_REDIRECTS: usize = 10;

/// Why a redirect was not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RedirectRefused {
    #[error("the download server redirected a secure link to an insecure http address")]
    Downgrade,
    #[error("the download server redirected too many times")]
    TooMany,
}

/// reqwest's default policy (up to ten redirects), except that once a chain
/// has used https it never continues over plain http, where the file could
/// be swapped in transit.
pub fn redirect_policy() -> Policy {
    Policy::custom(|attempt| match check_redirect(attempt.previous(), attempt.url()) {
        Ok(()) => attempt.follow(),
        Err(refused) => attempt.error(refused),
    })
}

/// `previous` starts with the original request's url, as reqwest passes it.
pub fn check_redirect(previous: &[Url], next: &Url) -> Result<(), RedirectRefused> {
    if previous.len() > MAX_REDIRECTS {
        return Err(RedirectRefused::TooMany);
    }
    if next.scheme() != "https" && previous.iter().any(|url| url.scheme() == "https") {
        return Err(RedirectRefused::Downgrade);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(list: &[&str]) -> Vec<Url> {
        list.iter().map(|url| Url::parse(url).unwrap()).collect()
    }

    fn next(url: &str) -> Url {
        Url::parse(url).unwrap()
    }

    #[test]
    fn https_to_http_is_refused_anywhere_in_the_chain() {
        let start = urls(&["https://cdn.example.com/file.7z"]);
        assert_eq!(
            check_redirect(&start, &next("http://cdn.example.com/file.7z")),
            Err(RedirectRefused::Downgrade)
        );
        let chain = urls(&["https://cdn.example.com/a", "https://mirror.example.com/b"]);
        assert_eq!(
            check_redirect(&chain, &next("http://mirror.example.com/c")),
            Err(RedirectRefused::Downgrade)
        );
    }

    #[test]
    fn upgrades_and_same_scheme_redirects_are_followed() {
        let plain = urls(&["http://cdn.example.com/file.7z"]);
        assert_eq!(check_redirect(&plain, &next("https://cdn.example.com/file.7z")), Ok(()));
        assert_eq!(check_redirect(&plain, &next("http://mirror.example.com/file.7z")), Ok(()));
        let secure = urls(&["https://cdn.example.com/file.7z"]);
        assert_eq!(check_redirect(&secure, &next("https://mirror.example.com/file.7z")), Ok(()));
    }

    #[test]
    fn the_tenth_redirect_is_followed_and_the_eleventh_is_not() {
        let ten: Vec<Url> = (0..10).map(|n| next(&format!("https://cdn.example.com/{n}"))).collect();
        assert_eq!(check_redirect(&ten, &next("https://cdn.example.com/10")), Ok(()));
        let eleven: Vec<Url> = (0..11).map(|n| next(&format!("https://cdn.example.com/{n}"))).collect();
        assert_eq!(
            check_redirect(&eleven, &next("https://cdn.example.com/11")),
            Err(RedirectRefused::TooMany)
        );
    }
}
