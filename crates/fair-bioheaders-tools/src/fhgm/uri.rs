// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The RFC 3986 `URI` production ([`super::is_uri`]).

fn unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~')
}

fn sub_delim(c: u8) -> bool {
    matches!(
        c,
        b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
    )
}

/// `*( allowed / pct-encoded )` over all of `s`.
fn run(s: &[u8], allowed: impl Fn(u8) -> bool) -> bool {
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%' {
            if i + 2 < s.len() && s[i + 1].is_ascii_hexdigit() && s[i + 2].is_ascii_hexdigit() {
                i += 3;
                continue;
            }
            return false;
        }
        if !allowed(s[i]) {
            return false;
        }
        i += 1;
    }
    true
}

fn pchar(c: u8) -> bool {
    unreserved(c) || sub_delim(c) || c == b':' || c == b'@'
}

fn h16(s: &[u8]) -> bool {
    (1..=4).contains(&s.len()) && s.iter().all(u8::is_ascii_hexdigit)
}

fn dec_octet(s: &[u8]) -> bool {
    // `25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?`
    match s {
        [a] => a.is_ascii_digit(),
        [a, b] => (a.is_ascii_digit()) && b.is_ascii_digit(),
        [a, b, c] => {
            c.is_ascii_digit()
                && b.is_ascii_digit()
                && match a {
                    b'0' | b'1' => true,
                    b'2' => *b < b'5' || (*b == b'5' && *c <= b'5'),
                    _ => false,
                }
        }
        _ => false,
    }
}

fn ipv4(s: &[u8]) -> bool {
    let parts: Vec<&[u8]> = s.split(|&c| c == b'.').collect();
    parts.len() == 4 && parts.iter().all(|p| dec_octet(p))
}

fn ls32_groups(groups: &[&[u8]]) -> Option<usize> {
    // The number of 16-bit pieces a valid tail occupies, or None.
    match groups {
        [] => None,
        [last] if ipv4(last) => Some(2),
        [_] => None,
        _ => {
            let (last, rest) = groups.split_last().unwrap();
            if ipv4(last) && rest.iter().all(|g| h16(g)) {
                Some(rest.len() + 2)
            } else if groups.iter().all(|g| h16(g)) {
                Some(groups.len())
            } else {
                None
            }
        }
    }
}

fn ipv6(s: &[u8]) -> bool {
    let text = s;
    let double = text.windows(2).position(|w| w == b"::");
    let split = |part: &[u8]| -> Vec<Vec<u8>> {
        if part.is_empty() {
            Vec::new()
        } else {
            part.split(|&c| c == b':').map(<[u8]>::to_vec).collect()
        }
    };
    match double {
        None => {
            let groups = split(text);
            let refs: Vec<&[u8]> = groups.iter().map(Vec::as_slice).collect();
            refs.len() >= 2 && ls32_groups(&refs) == Some(8)
        }
        Some(at) => {
            let (left, right) = (&text[..at], &text[at + 2..]);
            if right.windows(2).any(|w| w == b"::") {
                return false;
            }
            let left = split(left);
            if left.iter().any(|g| !h16(g)) {
                return false;
            }
            let right = split(right);
            let rrefs: Vec<&[u8]> = right.iter().map(Vec::as_slice).collect();
            let right_pieces = if rrefs.is_empty() {
                Some(0)
            } else if rrefs.len() == 1 && !rrefs[0].contains(&b'.') {
                h16(rrefs[0]).then_some(1)
            } else {
                ls32_groups(&rrefs)
            };
            match right_pieces {
                // `::` stands for at least one piece.
                Some(r) => left.len() + r <= 7,
                None => false,
            }
        }
    }
}

fn ipvfuture(s: &[u8]) -> bool {
    // `v HEXDIG+ "." ( unreserved / sub-delims / ":" )+`. RFC 3986 allows
    // `V` too; `rfc3987`, which the reference uses, does not.
    let Some(rest) = s.strip_prefix(b"v") else {
        return false;
    };
    let Some(dot) = rest.iter().position(|&c| c == b'.') else {
        return false;
    };
    let (hex, tail) = (&rest[..dot], &rest[dot + 1..]);
    !hex.is_empty()
        && hex.iter().all(u8::is_ascii_hexdigit)
        && !tail.is_empty()
        && tail
            .iter()
            .all(|&c| unreserved(c) || sub_delim(c) || c == b':')
}

fn authority(s: &[u8]) -> bool {
    // `[ userinfo "@" ] host [ ":" port ]`; userinfo has no `@`.
    let (userinfo, hostport) = match s.iter().position(|&c| c == b'@') {
        Some(at) => (Some(&s[..at]), &s[at + 1..]),
        None => (None, s),
    };
    if let Some(userinfo) = userinfo {
        if !run(userinfo, |c| unreserved(c) || sub_delim(c) || c == b':') {
            return false;
        }
    }
    let (host, port) = if hostport.first() == Some(&b'[') {
        let Some(close) = hostport.iter().position(|&c| c == b']') else {
            return false;
        };
        let literal = &hostport[1..close];
        if !(ipv6(literal) || ipvfuture(literal)) {
            return false;
        }
        (None, &hostport[close + 1..])
    } else {
        match hostport.iter().position(|&c| c == b':') {
            Some(colon) => (Some(&hostport[..colon]), &hostport[colon..]),
            None => (Some(hostport), &hostport[hostport.len()..]),
        }
    };
    if let Some(host) = host {
        // reg-name (an IPv4 address is also a reg-name).
        if !run(host, |c| unreserved(c) || sub_delim(c)) {
            return false;
        }
    }
    match port {
        [] => true,
        [b':', digits @ ..] => digits.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}

fn path_abempty(s: &[u8]) -> bool {
    s.is_empty() || (s[0] == b'/' && run(s, |c| pchar(c) || c == b'/'))
}

/// RFC 3986 `URI`.
pub(super) fn uri(s: &[u8]) -> bool {
    let Some(colon) = s.iter().position(|&c| c == b':') else {
        return false;
    };
    let scheme = &s[..colon];
    if !(scheme.first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
    {
        return false;
    }
    let rest = &s[colon + 1..];
    let (rest, fragment) = match rest.iter().position(|&c| c == b'#') {
        Some(hash) => (&rest[..hash], Some(&rest[hash + 1..])),
        None => (rest, None),
    };
    let (hier, query) = match rest.iter().position(|&c| c == b'?') {
        Some(q) => (&rest[..q], Some(&rest[q + 1..])),
        None => (rest, None),
    };
    let tail_ok =
        |t: Option<&[u8]>| t.is_none_or(|t| run(t, |c| pchar(c) || c == b'/' || c == b'?'));
    if !tail_ok(query) || !tail_ok(fragment) {
        return false;
    }
    if let Some(after) = hier.strip_prefix(b"//") {
        let end = after.iter().position(|&c| c == b'/').unwrap_or(after.len());
        authority(&after[..end]) && path_abempty(&after[end..])
    } else {
        // path-absolute, path-rootless or path-empty: segments of pchar;
        // path-absolute's first segment is non-empty (`//` is authority).
        run(hier, |c| pchar(c) || c == b'/')
    }
}
