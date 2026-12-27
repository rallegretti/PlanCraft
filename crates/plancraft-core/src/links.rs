//! Links in text, found without structuring it (issue #84).
//!
//! Anything that renders as text — notes, names, the hyperlink fields — can carry a URL, and the
//! app makes it clickable. [`find`] scans for them; it never changes the text, so a link is
//! wherever the writer put it. Detection is by scheme (a real one: http, https, ftp, mailto) or
//! by shape (a host name with a suffix a real domain can have). What the scanner passes, the
//! app may hand to the system's browser or mail handler, so [`openable`] is the stricter check
//! those clicks use: only a scheme URL, never a bare `example.com` (which could be a typo) and
//! never `file://` (which could point anywhere on the machine).

/// The longest text scanned (notes are capped at [`crate::limits::MAX_NOTES_CHARS`]; this is a
/// stop so a caller that forgot the cap cannot hang a render pass).
const MAX_SCAN: usize = 200_000;
/// The shortest thing that can be a link: `x.io` (a host with a two-letter suffix) or `a@b.cd`.
const MIN_HOST: usize = 4;
/// Suffixes a real domain ends in: the general ones, then two-letter country codes.
const SUFFIXES: [&str; 11] = ["com", "org", "net", "edu", "gov", "mil", "int", "info", "io", "ai", "co"];
/// Schemes a link may start with (lowercase; the scanner is case-insensitive on them).
const SCHEMES: [&str; 4] = ["http://", "https://", "ftp://", "mailto:"];

/// A link in text: where it starts and ends (byte offsets, on character bounds) and the scheme
/// it carries, when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub start: usize,
    pub end: usize,
    /// `http`, `https`, `ftp` or `mailto`, when the link starts with one; a bare host has none.
    pub scheme: Option<&'static str>,
}

impl Link {
    /// The link's text.
    pub fn text<'a>(&self, s: &'a str) -> &'a str {
        s.get(self.start..self.end).unwrap_or_default()
    }
}

/// Whether the character can be in a link: anything but a space or a control character.
/// (Punctuation can: trailing periods are trimmed by [`trim_link`].)
fn link_char(c: char) -> bool {
    !c.is_whitespace() && !c.is_control()
}

/// Whether `s` at `at` starts a scheme we open (`HTTP://` counts; the scheme is lowercased).
fn scheme_at(s: &str, at: usize) -> Option<(&'static str, usize)> {
    let rest = s.get(at..)?;
    for name in SCHEMES {
        if rest.len() >= name.len() {
            let head = rest.get(..name.len())?;
            if head.eq_ignore_ascii_case(name) {
                return Some((name.split(':').next().unwrap_or(name), name.len()));
            }
        }
    }
    None
}

/// A domain label: letters, digits, hyphens (and anything non-ASCII, for IDN names).
fn host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || (!c.is_ascii() && !c.is_control() && !c.is_whitespace())
}

/// A character that may be part of a bare host run as written (host characters, dots, and the
/// `@` of a userinfo in a scheme URL): an address in the middle of a host-looking run, without a
/// scheme, is text (an email typed without `mailto:` is not opened as a web link).
fn host_run_char(c: char) -> bool {
    host_char(c) || c == '.' || c == '@'
}

/// Whether the host that ends at `end` (having started at `start`) has a domain suffix: its last
/// dot-separated label is a known one, at least two characters. A trailing dot (the sentence's)
/// is not part of the host.
fn has_suffix(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    match host.rsplit_once('.') {
        None => false,
        Some((_, label)) if label.len() < 2 => false,
        Some((_, label)) => {
            SUFFIXES.iter().any(|s| label.eq_ignore_ascii_case(s)) || (label.len() == 2 && label.chars().all(|c| c.is_ascii_alphabetic()))
        }
    }
}

/// Trims the punctuation a sentence hangs on a link with: `https://x.io.` is `https://x.io`,
/// and `https://x.io),` ends at the `)`.
fn trim_link(text: &str, start: usize, mut end: usize) -> usize {
    while end > start {
        let Some(last) = text.get(start..end).and_then(|t| t.chars().last()) else { break };
        let closed = last == ')' && !text.get(start..end).is_none_or(|t| t.matches('(').count() <= t.matches(')').count());
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'') || (last == ')' && !closed) {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

/// The links in `text`, in order, non-overlapping. A link is a scheme URL (`https://…`,
/// `mailto:…`) or a host with a domain suffix (`example.com`, `intranet.corp.gov`); either may
/// carry a path, query or fragment. Text past [`MAX_SCAN`] is not scanned, and the scan is
/// linear: a render pass over a long note stays fast.
pub fn find(text: &str) -> Vec<Link> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_SCAN {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        // Work on character bounds: a multi-byte character starts a link no differently from a
        // one-byte one, and offsets must land on boundaries for `str::get` to slice.
        let c = text[i..].chars().next().unwrap_or('\0');
        if !link_char(c) {
            i += c.len_utf8();
            continue;
        }
        // A scheme link: from here to the last link character.
        if let Some((scheme, skip)) = scheme_at(text, i) {
            let mut end = i + skip;
            while let Some(next) = text[end..].chars().next() {
                if !link_char(next) {
                    break;
                }
                end += next.len_utf8();
            }
            let end = trim_link(text, i, end);
            if end > i + skip {
                out.push(Link { start: i, end, scheme: Some(scheme) });
                i = end;
                continue;
            }
        }
        // A bare host: a run of host characters with a dot and a suffix in it, then a path when
        // the text continues with one (`/`, `?` or `#` …). A run holding an `@` (a userinfo, or
        // an email address) without a scheme is text: the scanner does not pick a host out of
        // the middle of it.
        let is_host_start = host_char(c)
            && (i == 0 || {
                let prev = text[..i].chars().last().unwrap_or('\0');
                !(host_run_char(prev) || prev == '@')
            });
        if is_host_start {
            let mut j = i;
            let mut dots = 0usize;
            let mut at = false;
            while let Some(next) = text[j..].chars().next() {
                if next == '.' {
                    dots += 1;
                    j += 1;
                } else if next == '@' {
                    at = true;
                    j += 1;
                } else if host_char(next) {
                    j += next.len_utf8();
                } else {
                    break;
                }
            }
            // The host as written ends at `j`; a trailing dot belongs to the sentence, and a path
            // follows only when a `/`, `?` or `#` is next (a period after a host is a sentence's).
            let host = text.get(i..j).unwrap_or_default().strip_suffix('.').unwrap_or(text.get(i..j).unwrap_or_default());
            let host_end = i + host.len();
            if !at && dots > 0 && has_suffix(host) && host.len() >= MIN_HOST {
                let mut end = host_end;
                if text.get(host_end..).is_some_and(|t| t.starts_with('/') || t.starts_with('?') || t.starts_with('#')) {
                    while let Some(next) = text[end..].chars().next() {
                        if !link_char(next) {
                            break;
                        }
                        end += next.len_utf8();
                    }
                    let end = trim_link(text, i, end);
                    if end > host_end {
                        out.push(Link { start: i, end, scheme: None });
                        i = end;
                        continue;
                    }
                }
                out.push(Link { start: i, end: trim_link(text, i, host_end), scheme: None });
                i = host_end;
                continue;
            }
        }
        i += c.len_utf8();
    }
    out
}

/// Whether the app may hand `text`'s link to the system opener: it must carry a scheme we open
/// (`http`, `https`, `ftp` or `mailto`). A bare `example.com` is rendered as a link but not
/// opened until it is written with its scheme, and `file://` is never opened.
pub fn openable(text: &str) -> Option<&str> {
    let t = text.trim();
    let (scheme, _) = scheme_at(t, 0)?;
    let rest =
        t.get(SCHEMES.iter().find(|s| s.split(':').next().unwrap_or(s).eq_ignore_ascii_case(scheme)).map(|s| s.len()).unwrap_or(0)..)?;
    (!rest.is_empty()).then_some(t)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]
    use super::*;

    fn spans(text: &str) -> Vec<&str> {
        find(text).into_iter().map(|l| l.text(text)).collect()
    }

    #[test]
    fn schemes_are_found_with_their_paths() {
        assert_eq!(spans("see https://example.com/x?y=1#f there"), ["https://example.com/x?y=1#f"]);
        assert_eq!(spans("http://10.0.0.4:8080/plan"), ["http://10.0.0.4:8080/plan"]);
        assert_eq!(spans("HTTPS://EXAMPLE.COM/PATH"), ["HTTPS://EXAMPLE.COM/PATH"]);
        assert_eq!(spans("mail me at mailto:a.b@example.com?subject=hi"), ["mailto:a.b@example.com?subject=hi"]);
        assert_eq!(spans("ftp://files.example.net/pub/"), ["ftp://files.example.net/pub/"]);
    }

    #[test]
    fn bare_hosts_are_found_and_trimmed() {
        assert_eq!(spans("on example.com, or later"), ["example.com"]);
        assert_eq!(spans("(see example.org.)"), ["example.org"]);
        assert_eq!(spans("at docs.example.com/manual/intro.html now"), ["docs.example.com/manual/intro.html"]);
        assert_eq!(spans("https://example.com), done"), ["https://example.com"]);
        assert_eq!(spans("intranet.corp.gov/page"), ["intranet.corp.gov/page"]);
        assert_eq!(spans("the site is example.io"), ["example.io"]);
    }

    #[test]
    fn non_links_stay_text() {
        assert!(spans("e.g. this and 3.14 and v1.2").is_empty());
        assert!(spans("a.b").is_empty(), "too short to be a host");
        assert!(spans("see file://C:/x and note.exe").is_empty(), "no suffix list hit");
        assert!(spans("example.committment").is_empty(), "the suffix is not the whole label");
        assert!(spans("someone@example.com").is_empty(), "an email without mailto: is not opened");
        assert!(spans("").is_empty());
    }

    #[test]
    fn offsets_land_on_character_bounds() {
        let text = "before ☃ example.com/✓ after";
        let found = find(text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text(text), "example.com/✓");
    }

    #[test]
    fn long_text_without_links_scans_fast() {
        let text = "word ".repeat(40_000);
        let start = std::time::Instant::now();
        assert!(find(&text).is_empty());
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "a scan must stay linear");
    }

    #[test]
    fn openable_takes_only_schemes() {
        assert_eq!(openable("https://example.com/x"), Some("https://example.com/x"));
        assert_eq!(openable(" mailto:a@b.com "), Some("mailto:a@b.com"));
        assert_eq!(openable("example.com"), None);
        assert_eq!(openable("file:///etc/passwd"), None);
        assert_eq!(openable(""), None);
        assert_eq!(openable("https://"), None, "a scheme with nothing after it is not a link");
    }
}
