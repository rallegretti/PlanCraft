//! `plancraft://` links (issue #81): a web page hands the app the server, the account, the plan
//! and (optionally) the key fingerprint to pin, and the person still signs in.
//!
//! `plancraft://open?server=plans.example.com:47340&fingerprint=XXXX&account=pat&plan=Alpha.plancraft`
//!
//! Only the "open" host is understood; unknown parameters are ignored; a parameter that looks
//! like it carries a secret is refused outright (a link must never appear to carry one).
//! Nothing is parsed beyond what Open from Server asks for; nothing connects by itself.

/// The longest link parsed, and the longest single field.
const MAX_LINK: usize = 2_000;
const MAX_FIELD: usize = 300;

/// What a link asks for.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LinkRequest {
    /// The server's address, normalised (`host` or `host:port`; the default port is added).
    pub server: String,
    /// The account to sign in as (the password is never in the link).
    pub account: String,
    /// The plan's name on the server.
    pub plan: String,
    /// The server's key fingerprint to pin (empty: the first-visit check shows it instead).
    pub fingerprint: String,
}

/// A query value with its `%` escapes decoded (`%20` a space, `%2f` a slash), as a link's
/// writer means it. A bad escape stays as written (the field checks catch what it makes).
fn decode(value: &str) -> String {
    if !value.contains('%') {
        return value.to_string();
    }
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'%')
            && value.get(i + 1..i + 3).filter(|h| h.len() == 2).and_then(|hex| u8::from_str_radix(hex, 16).ok()).is_some_and(|b| {
                out.push(b);
                true
            })
        {
            i += 3;
            continue;
        }
        let c = value.get(i..).and_then(|rest| rest.chars().next()).unwrap_or('%');
        out.extend_from_slice(c.encode_utf8(&mut [0u8; 4]).as_bytes());
        i += c.len_utf8();
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl LinkRequest {
    /// Parses a `plancraft://` link. Anything else, and anything malformed, is an error saying
    /// what the link should look like.
    pub fn parse(text: &str) -> Result<LinkRequest, String> {
        let t = text.trim();
        if t.len() > MAX_LINK {
            return Err("this plancraft link is too long".into());
        }
        // The scheme is case-insensitive; the prefix is found without allocating.
        let rest = if let Some(r) = t.strip_prefix("plancraft://") {
            r
        } else if t.get(..12.min(t.len())).is_some_and(|h| h.eq_ignore_ascii_case("plancraft://")) {
            t.get(12..).unwrap_or_default()
        } else {
            return Err("this is not a plancraft link (it starts plancraft://open?server=…)".into());
        };
        let (host, query) = match rest.split_once('?') {
            Some((h, q)) => (h, Some(q)),
            None => (rest, None),
        };
        if !host.eq_ignore_ascii_case("open") {
            return Err(format!("this plancraft link's first part is '{host}', not 'open'"));
        }
        let mut out = LinkRequest::default();
        if let Some(q) = query {
            for pair in q.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let (key, value) = match pair.split_once('=') {
                    Some((k, v)) => (k, v),
                    None => (pair, ""),
                };
                if key.eq_ignore_ascii_case("password") || key.eq_ignore_ascii_case("pass") || key.eq_ignore_ascii_case("token") {
                    return Err(format!("a plancraft link never carries a '{key}' (type the password in PlanCraft)"));
                }
                if value.len() > MAX_FIELD {
                    return Err("a plancraft link's field is too long".into());
                }
                // Unknown parameters are ignored (forward-compatible).
                if key.eq_ignore_ascii_case("server") {
                    out.server =
                        plancraft_server::link::normalise_address(&decode(value)).map_err(|e| format!("the link's server: {e}"))?;
                } else if key.eq_ignore_ascii_case("account") || key.eq_ignore_ascii_case("user") {
                    out.account = decode(value).trim().to_string();
                } else if key.eq_ignore_ascii_case("plan") {
                    out.plan = decode(value).trim().to_string();
                } else if key.eq_ignore_ascii_case("fingerprint") {
                    out.fingerprint = decode(value).trim().to_string();
                }
            }
        }
        if out.server.is_empty() {
            return Err("the plancraft link names no server (server=host:port)".into());
        }
        if out.plan.is_empty() {
            return Err("the plancraft link names no plan (plan=Name.plancraft)".into());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_link_parses_with_the_port_added() {
        let r = LinkRequest::parse("plancraft://open?server=plans.example.com&fingerprint=338c%20aede&account=pat&plan=Alpha.plancraft")
            .expect("parses");
        assert_eq!(r.server, "plans.example.com:47340");
        assert_eq!(r.account, "pat");
        assert_eq!(r.plan, "Alpha.plancraft");
        assert_eq!(r.fingerprint, "338c aede", "URL %20 decodes to the space the pinning UI shows");
    }

    #[test]
    fn the_scheme_and_host_are_case_insensitive_and_the_default_port_fills_in() {
        let r = LinkRequest::parse("PLANCRAFT://OPEN?server=PC&plan=P.plancraft&account=A").expect("parses");
        assert_eq!(r.server, "pc:47340");
    }

    #[test]
    fn ipv6_and_port_forms_normalise() {
        for (given, want) in [("office-pc:47340", "office-pc:47340"), ("[2001:db8::1]:51000", "[2001:db8::1]:51000")] {
            let r = LinkRequest::parse(&format!("plancraft://open?server={given}&plan=P.plancraft")).expect("parses");
            assert_eq!(r.server, want);
        }
    }

    #[test]
    fn missing_or_malformed_parts_are_refused_with_a_plain_message() {
        for bad in [
            "",
            "https://example.com/",
            "plancraft:",
            "plancraft://",
            "plancraft://other?server=x&plan=P.plancraft",
            "plancraft://open",
            "plancraft://open?plan=P.plancraft",
            "plancraft://open?server=pc",
        ] {
            let e = LinkRequest::parse(bad).unwrap_err();
            assert!(!e.is_empty(), "{bad}: {e}");
        }
        let e = LinkRequest::parse("plancraft://open?server=a b&plan=P.plancraft").unwrap_err();
        assert!(e.contains("server"), "{e}");
    }

    #[test]
    fn secret_like_parameters_are_refused_and_unknown_ones_ignored() {
        for key in ["password", "PASSWORD", "pass", "token"] {
            let e = LinkRequest::parse(&format!("plancraft://open?server=pc&plan=P.plancraft&{key}=x")).unwrap_err();
            assert!(e.contains("never carries"), "{key}: {e}");
        }
        let r = LinkRequest::parse("plancraft://open?server=pc&plan=P.plancraft&colour=blue&future=1").expect("ignored");
        assert_eq!(r.plan, "P.plancraft");
    }

    #[test]
    fn oversized_links_and_fields_are_refused() {
        let long_plan = "P".repeat(MAX_FIELD + 1) + ".plancraft";
        let e = LinkRequest::parse(&format!("plancraft://open?server=pc&plan={long_plan}")).unwrap_err();
        assert!(e.contains("long"), "{e}");
        let long = format!("plancraft://open?server=pc&plan=P.plancraft&x={}", "y".repeat(MAX_LINK));
        assert!(LinkRequest::parse(&long).is_err());
    }
}
