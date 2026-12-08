//! Callback addresses: where a peer asks to be called back.
//!
//! A peer names its own address in the message that starts a negotiation
//! (`callbackAddress`, `[DSP §8.2.2]`, `[DSP §8.3.3]`). The crate only checks its form; whether
//! to call it is the caller's decision, made by [`Ctx::callbacks`](crate::negotiation::Ctx)
//! before any process exists. [`https_only`] is the policy to start from.

use alloc::string::String;
use core::fmt;

/// The longest callback address accepted, in bytes.
pub const MAX_CALLBACK_BYTES: usize = 2048;

/// An absolute `https` or `http` URL without userinfo, query or fragment, and without a
/// trailing `/`.
///
/// ```
/// use dataspace::CallbackUrl;
/// let base = CallbackUrl::parse("https://consumer.example/dsp/")?;
/// assert_eq!(base.as_str(), "https://consumer.example/dsp");
/// assert_eq!(
///     base.join(&["negotiations", "urn:uuid:1", "offers"]),
///     "https://consumer.example/dsp/negotiations/urn:uuid:1/offers",
/// );
/// assert!(CallbackUrl::parse("https://user@consumer.example").is_err());
/// # Ok::<(), dataspace::callback::CallbackError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallbackUrl(String);

/// Why a string is not a [`CallbackUrl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallbackError {
    /// Longer than [`MAX_CALLBACK_BYTES`].
    TooLong,
    /// Not `https://` or `http://`.
    Scheme,
    /// No host, or a malformed port.
    Host,
    /// Contains userinfo (`user@`).
    Userinfo,
    /// Contains a query (`?`) or a fragment (`#`).
    QueryOrFragment,
    /// Contains whitespace, a control character or a backslash.
    Character,
}

impl fmt::Display for CallbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLong => "a callback address must not be longer than 2048 bytes",
            Self::Scheme => "a callback address must be an https or http URL",
            Self::Host => "a callback address must name a host, with a numeric port if any",
            Self::Userinfo => "a callback address must not contain userinfo",
            Self::QueryOrFragment => "a callback address must not contain a query or fragment",
            Self::Character => {
                "a callback address must not contain whitespace, control characters or backslashes"
            }
        })
    }
}

impl core::error::Error for CallbackError {}

impl CallbackUrl {
    /// Checks the form of `raw`; the scheme is lowercased and a trailing `/` removed.
    ///
    /// # Errors
    ///
    /// [`CallbackError`] names the first rule `raw` breaks.
    pub fn parse(raw: &str) -> Result<Self, CallbackError> {
        if raw.len() > MAX_CALLBACK_BYTES {
            return Err(CallbackError::TooLong);
        }
        if raw.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
            return Err(CallbackError::Character);
        }
        if raw.contains(['?', '#']) {
            return Err(CallbackError::QueryOrFragment);
        }
        let (scheme, rest) = raw.split_once("://").ok_or(CallbackError::Scheme)?;
        let scheme = if scheme.eq_ignore_ascii_case("https") {
            "https"
        } else if scheme.eq_ignore_ascii_case("http") {
            "http"
        } else {
            return Err(CallbackError::Scheme);
        };
        let authority = rest.split('/').next().unwrap_or_default();
        if authority.contains('@') {
            return Err(CallbackError::Userinfo);
        }
        let host = match authority.rsplit_once(':') {
            // An IPv6 literal ends in `]`; anything after its last `:` is part of it.
            Some((host, port)) if !port.ends_with(']') => {
                if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(CallbackError::Host);
                }
                host
            }
            _ => authority,
        };
        if host.is_empty() || host.starts_with('[') != host.ends_with(']') {
            return Err(CallbackError::Host);
        }
        let mut url = String::with_capacity(raw.len());
        url.push_str(scheme);
        url.push_str("://");
        url.push_str(rest.trim_end_matches('/'));
        Ok(Self(url))
    }

    /// The address as it is stored and sent.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the scheme is `https`.
    pub fn is_https(&self) -> bool {
        self.0.starts_with("https://")
    }

    /// This address followed by `segments`, each percent-encoded as one path segment.
    pub fn join(&self, segments: &[&str]) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut url = self.0.clone();
        for segment in segments {
            url.push('/');
            for &b in segment.as_bytes() {
                if b.is_ascii_alphanumeric() || b"-._~:@!$&'()*+,;=".contains(&b) {
                    url.push(char::from(b));
                } else {
                    url.push('%');
                    for nibble in [b >> 4, b & 0x0f] {
                        if let Some(&c) = HEX.get(usize::from(nibble)) {
                            url.push(char::from(c));
                        }
                    }
                }
            }
        }
        url
    }
}

impl fmt::Display for CallbackUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::str::FromStr for CallbackUrl {
    type Err = CallbackError;
    fn from_str(raw: &str) -> Result<Self, CallbackError> {
        Self::parse(raw)
    }
}

/// The policy to start from: admit `https` addresses, refuse the rest.
///
/// Admitting an address is a promise to call it. Combine this with an allow-list of hosts
/// or a check at connect time that the resolved address is not internal (SSRF).
pub fn https_only(url: &CallbackUrl) -> bool {
    url.is_https()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_hosts_ports_and_paths() {
        for ok in [
            "https://example.com",
            "HTTPS://example.com:8443/a/b/",
            "http://localhost:8080/callback",
            "https://[::1]:443/x",
            "https://[::1]",
        ] {
            assert!(CallbackUrl::parse(ok).is_ok(), "{ok}");
        }
        assert_eq!(CallbackUrl::parse("HTTPS://example.com/a///").unwrap().as_str(), "https://example.com/a");
    }

    #[test]
    fn refuses_each_rule() {
        let cases = [
            ("ftp://example.com", CallbackError::Scheme),
            ("example.com", CallbackError::Scheme),
            ("https://", CallbackError::Host),
            ("https://example.com:", CallbackError::Host),
            ("https://example.com:x1", CallbackError::Host),
            ("https://a@example.com", CallbackError::Userinfo),
            ("https://example.com/?a", CallbackError::QueryOrFragment),
            ("https://example.com/#a", CallbackError::QueryOrFragment),
            ("https://exa mple.com", CallbackError::Character),
            ("https://example.com\\@evil", CallbackError::Character),
        ];
        for (raw, expected) in cases {
            assert_eq!(CallbackUrl::parse(raw), Err(expected), "{raw}");
        }
        let long = alloc::format!("https://example.com/{}", "a".repeat(2048));
        assert_eq!(CallbackUrl::parse(&long), Err(CallbackError::TooLong));
    }

    #[test]
    fn join_encodes_each_segment() {
        let base = CallbackUrl::parse("https://example.com/cb").unwrap();
        assert_eq!(
            base.join(&["negotiations", "a/b c?#"]),
            "https://example.com/cb/negotiations/a%2Fb%20c%3F%23"
        );
    }

    #[test]
    fn https_only_refuses_http() {
        assert!(https_only(&CallbackUrl::parse("https://a.example").unwrap()));
        assert!(!https_only(&CallbackUrl::parse("http://a.example").unwrap()));
    }
}
