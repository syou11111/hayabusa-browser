use std::path::Path;
use url::Url;

/// Resolves a CLI startup argument (URL or local `.html` file path) into a navigable URL.
pub fn resolve_startup_arg(arg: &str, search_template: &str, homepage: &str) -> String {
    let trimmed = arg.trim().trim_matches('"');
    if trimmed.is_empty() {
        return homepage.to_string();
    }
    let path = Path::new(trimmed);
    if path.is_file() {
        if let Ok(abs) = std::fs::canonicalize(path) {
            if let Ok(file_url) = Url::from_file_path(abs) {
                return file_url.to_string();
            }
        }
    }
    resolve_input(trimmed, search_template, homepage)
}

/// Resolves user input from the address bar into a navigable URL.
pub fn resolve_input(input: &str, search_template: &str, homepage: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return homepage.to_string();
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:")
        || lower.starts_with("edge:")
        || lower.starts_with("file://")
    {
        return trimmed.to_string();
    }

    if !trimmed.contains(char::is_whitespace) && looks_like_host(trimmed) {
        let host_part = trimmed.split('/').next().unwrap_or(trimmed);
        let host_only = host_part.split(':').next().unwrap_or(host_part);
        let scheme = if host_only.eq_ignore_ascii_case("localhost") || host_only == "127.0.0.1" {
            "http"
        } else {
            "https"
        };
        return format!("{scheme}://{trimmed}");
    }

    let encoded: String = url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
    search_template.replace("{}", &encoded)
}

fn looks_like_host(s: &str) -> bool {
    let host_and_port = s.split('/').next().unwrap_or(s);
    let host = host_and_port.split(':').next().unwrap_or(host_and_port);
    if host.is_empty() {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    // Check IPv4
    if host.split('.').count() == 4 && host.split('.').all(|oct| oct.parse::<u8>().is_ok()) {
        return true;
    }
    // Check domain with dot and valid TLD-like suffix (>= 2 ASCII alphabetic chars)
    if let Some((_, tld)) = host.rsplit_once('.') {
        let has_valid_prefix = !host.starts_with('.') && !host.contains("..");
        let valid_tld = tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic());
        return has_valid_prefix && valid_tld;
    }
    false
}

/// Extracts the normalized lowercase host/domain from a URL string.
pub fn extract_domain(url_str: &str) -> Option<String> {
    let parsed = Url::parse(url_str).ok()?;
    parsed.host_str().map(|h| h.to_ascii_lowercase())
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn base_site(host: &str) -> String {
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return host.to_string();
    }
    psl::domain_str(host).unwrap_or(host).to_string()
}

/// Returns true if `request_url` belongs to a different site than `source_url`.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn is_third_party(request_url: &str, source_url: &str) -> bool {
    let (Some(req_host), Some(src_host)) = (extract_domain(request_url), extract_domain(source_url)) else {
        return false;
    };
    if req_host == src_host {
        return false;
    }
    base_site(&req_host) != base_site(&src_host)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &str = "https://www.google.com/search?q={}";
    const HOME: &str = "https://www.google.com";

    #[test]
    fn keeps_explicit_schemes() {
        assert_eq!(
            resolve_input("https://example.com/a?b=1", SEARCH, HOME),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            resolve_input("http://localhost:3000", SEARCH, HOME),
            "http://localhost:3000"
        );
        assert_eq!(resolve_input("about:blank", SEARCH, HOME), "about:blank");
    }

    #[test]
    fn prepends_scheme_for_hosts() {
        assert_eq!(
            resolve_input("rust-lang.org", SEARCH, HOME),
            "https://rust-lang.org"
        );
        assert_eq!(
            resolve_input("localhost:8080/test", SEARCH, HOME),
            "http://localhost:8080/test"
        );
        assert_eq!(
            resolve_input("127.0.0.1:5173", SEARCH, HOME),
            "http://127.0.0.1:5173"
        );
        assert_eq!(
            resolve_input("192.168.1.1", SEARCH, HOME),
            "https://192.168.1.1"
        );
    }

    #[test]
    fn searches_for_queries() {
        assert_eq!(
            resolve_input("rust webview2", SEARCH, HOME),
            "https://www.google.com/search?q=rust+webview2"
        );
        let jp = resolve_input("超軽量 ブラウザ", SEARCH, HOME);
        assert!(jp.starts_with("https://www.google.com/search?q="));
        assert!(!jp.contains(' '));
        assert_eq!(
            resolve_input("hello", SEARCH, HOME),
            "https://www.google.com/search?q=hello"
        );
    }

    #[test]
    fn empty_input_returns_homepage() {
        assert_eq!(resolve_input("   ", SEARCH, HOME), HOME);
    }

    #[test]
    fn extracts_domain() {
        assert_eq!(
            extract_domain("https://WWW.Example.com/path"),
            Some("www.example.com".to_string())
        );
        assert_eq!(extract_domain("not a url"), None);
    }

    #[test]
    fn detects_third_party_hosts() {
        assert!(!is_third_party(
            "https://example.com/app.js",
            "https://example.com/index.html"
        ));
        assert!(!is_third_party(
            "https://cdn.example.com/app.js",
            "https://www.example.com/index.html"
        ));
        assert!(is_third_party(
            "https://tracker.other.net/pixel.js",
            "https://www.example.com/index.html"
        ));
        assert!(!is_third_party("not-a-url", "https://example.com"));
    }

    #[test]
    fn detects_third_party_with_public_suffix_list() {
        assert!(is_third_party(
            "https://a.co.jp/script.js",
            "https://b.co.jp/index.html"
        ));
        assert!(!is_third_party(
            "https://sub.example.co.jp/script.js",
            "https://www.example.co.jp/index.html"
        ));
        assert!(is_third_party(
            "https://foo.github.io/app.js",
            "https://bar.github.io/index.html"
        ));
    }

    #[test]
    fn resolves_startup_urls() {
        assert_eq!(
            resolve_startup_arg("https://example.com/a", SEARCH, HOME),
            "https://example.com/a"
        );
        assert_eq!(resolve_startup_arg("", SEARCH, HOME), HOME);
    }
}
