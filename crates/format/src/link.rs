//! The form a link's URL must have (`spec/results/result-file.md`, Links): a strict `https`
//! subset a person can read, which can't name one site while opening another.
//!
//! The engine refuses a result link outside it, and a surface checks it again before handing the
//! exact string to the operating system, so both read the one grammar here. It reads the string
//! alone: nothing is decoded, resolved or fetched.

/// The longest host the form accepts, in characters.
const MAX_HOST: usize = 253;
/// The longest host label, in characters.
const MAX_HOST_LABEL: usize = 63;
/// The highest port.
const MAX_PORT: u32 = 65_535;

/// Whether `url` has the form of a link's URL.
pub fn is_link_url(url: &str) -> bool {
    link_host(url).is_some()
}

/// The host of a URL that has the form of a link's URL, as written; none for any other string.
/// It is the one part of the address that says which site a link opens.
pub fn link_host(url: &str) -> Option<&str> {
    // The scheme is matched exactly, so `HTTPS://` is refused.
    let rest = url.strip_prefix("https://")?;
    let host_end = rest
        .bytes()
        .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.'))
        .unwrap_or(rest.len());
    let (host, mut tail) = rest.split_at(host_end);
    if host.len() > MAX_HOST || !host.split('.').all(host_label) {
        return None;
    }
    if let Some(after) = tail.strip_prefix(':') {
        let digits = after
            .bytes()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(after.len());
        if !port(&after[..digits]) {
            return None;
        }
        tail = &after[digits..];
    }
    // What follows the authority starts a path, a query or a fragment, or nothing does.
    if !(tail.is_empty() || tail.starts_with(['/', '?', '#'])) {
        return None;
    }
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((before, fragment)) => (before, Some(fragment)),
        None => (tail, None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (before_fragment, None),
    };
    let fits = characters(path.as_bytes(), b"/")
        && query.is_none_or(|query| characters(query.as_bytes(), b"/?"))
        && fragment.is_none_or(|fragment| characters(fragment.as_bytes(), b"/?"));
    fits.then_some(host)
}

/// One host label: 1 to 63 letters, digits and hyphens, starting and ending with a letter or a
/// digit.
fn host_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(first), Some(last)) => {
            bytes.len() <= MAX_HOST_LABEL
                && first.is_ascii_alphanumeric()
                && last.is_ascii_alphanumeric()
                && bytes
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        }
        _ => false,
    }
}

/// A port: one to five digits, the first not zero, at most 65535.
fn port(digits: &str) -> bool {
    !digits.is_empty()
        && digits.len() <= 5
        && !digits.starts_with('0')
        && digits.parse::<u32>().is_ok_and(|value| value <= MAX_PORT)
}

/// Whether every byte is a `pchar` or one of `extra`, with each percent sign followed by two
/// hexadecimal digits.
fn characters(bytes: &[u8], extra: &[u8]) -> bool {
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%' {
            let escaped = bytes
                .get(index + 1..index + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
            if !escaped {
                return false;
            }
            index += 3;
            continue;
        }
        if !(pchar(byte) || extra.contains(&byte)) {
            return false;
        }
        index += 1;
    }
    true
}

/// An unreserved character, a sub-delimiter, `:` or `@`: a `pchar` short of its escapes.
fn pchar(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_is_read_from_an_accepted_url_as_written() {
        for (url, host) in [
            ("https://example.com", "example.com"),
            ("https://Example.COM/Path", "Example.COM"),
            ("https://127.0.0.1:65535/", "127.0.0.1"),
            ("https://example.com:1?q=a/b?c#f/x?y", "example.com"),
            ("https://example.com#top", "example.com"),
            (
                "https://xn--bcher-kva.example/a%2Fb",
                "xn--bcher-kva.example",
            ),
            (
                "https://a-b.example.com/~u/(x);y=z,w*!$'+@:_.-",
                "a-b.example.com",
            ),
        ] {
            assert_eq!(link_host(url), Some(host), "{url}");
        }
    }

    #[test]
    fn every_kind_of_url_outside_the_form_is_refused() {
        for url in [
            "",
            "https://",
            "http://example.com/",
            "HTTPS://example.com/",
            "Https://example.com/",
            "example.com",
            "javascript:alert(1)",
            "https://github.com@example.org/",
            "https://user:pass@example.org/",
            "https://example.com/a b",
            "https://b\u{fc}cher.example/",
            "https://example.com/\u{e9}",
            "https://example.com:0/",
            "https://example.com:065/",
            "https://example.com:65536/",
            "https://example.com:123456/",
            "https://example.com:/",
            "https://example.com:x/",
            "https://-bad.example/",
            "https://bad-.example/",
            "https://example.com./",
            "https://.example.com/",
            "https://exa..mple.com/",
            "https://[::1]/",
            "https://example.com/%zz",
            "https://example.com/%4",
            "https://example.com/?token=[redacted]",
            "https://example.com/#a#b",
            "https://example.com/\u{7f}",
            "https://example.com/\\",
            "https://example.com/\"",
            "https://example.com/<x>",
        ] {
            assert_eq!(link_host(url), None, "{url:?}");
            assert!(!is_link_url(url), "{url:?}");
        }
    }

    #[test]
    fn host_and_label_lengths_are_bounded() {
        let label = "a".repeat(MAX_HOST_LABEL);
        assert!(is_link_url(&format!("https://{label}.example/")));
        assert!(!is_link_url(&format!("https://{label}a.example/")));
        let host = format!("{label}.{label}.{label}.{}", "b".repeat(61));
        assert_eq!(host.len(), MAX_HOST);
        assert!(is_link_url(&format!("https://{host}/")));
        assert!(!is_link_url(&format!("https://{host}b/")));
    }
}
