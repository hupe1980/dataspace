//! Identifiers: one type per kind, so a provider's process id is never passed where a
//! consumer's is expected.
//!
//! Every identifier is an opaque, non-empty string of at most [`MAX_ID_BYTES`] bytes
//! without control characters. The specification asks for URIs `[DSP §7.2]` but its own
//! examples use ids that are not valid URNs, so the crate checks only what keeps an id
//! safe to store, log and put in a URL path.
//!
//! ```compile_fail,E0308
//! use dataspace::id::{ConsumerPid, ProviderPid};
//! fn wants_consumer(_: &ConsumerPid) {}
//! let provider: ProviderPid = "urn:uuid:1".parse().unwrap();
//! wants_consumer(&provider); // a provider's id is not a consumer's
//! ```

use alloc::string::String;
use core::fmt;
use core::str::FromStr;

/// The longest identifier accepted, in bytes.
pub const MAX_ID_BYTES: usize = 256;

/// Why a string is not an identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum IdError {
    /// The string is empty.
    Empty,
    /// The string is longer than [`MAX_ID_BYTES`].
    TooLong,
    /// The string contains a control character.
    Control,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "an identifier must not be empty",
            Self::TooLong => "an identifier must not be longer than 256 bytes",
            Self::Control => "an identifier must not contain control characters",
        })
    }
}

impl core::error::Error for IdError {}

pub(crate) fn check(raw: &str) -> Result<(), IdError> {
    if raw.is_empty() {
        Err(IdError::Empty)
    } else if raw.len() > MAX_ID_BYTES {
        Err(IdError::TooLong)
    } else if raw.chars().any(char::is_control) {
        Err(IdError::Control)
    } else {
        Ok(())
    }
}

/// `urn:uuid:` and a version-4 UUID made from 16 caller-supplied random bytes.
pub(crate) fn mint_urn(bytes: [u8; 16]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut b = bytes;
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 9562 variant
    let mut out = String::with_capacity(45);
    out.push_str("urn:uuid:");
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        for nibble in [byte >> 4, byte & 0x0f] {
            if let Some(&c) = HEX.get(usize::from(nibble)) {
                out.push(char::from(c));
            }
        }
    }
    out
}

macro_rules! identifier {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Checks `raw` and wraps it.
            ///
            /// # Errors
            ///
            /// [`IdError`] when `raw` is empty, longer than [`MAX_ID_BYTES`] or contains a
            /// control character.
            pub fn new(raw: impl Into<String>) -> Result<Self, IdError> {
                let raw = raw.into();
                check(&raw)?;
                Ok(Self(raw))
            }

            /// The identifier as written on the wire.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            #[allow(dead_code)]
            pub(crate) fn minted(bytes: [u8; 16]) -> Self {
                Self(mint_urn(bytes))
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(raw: &str) -> Result<Self, IdError> {
                Self::new(raw)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = IdError;
            fn try_from(raw: &str) -> Result<Self, IdError> {
                Self::new(raw)
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(raw: String) -> Result<Self, IdError> {
                Self::new(raw)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

identifier! {
    /// The provider's id of a contract negotiation (`providerPid`), minted by the provider.
    ProviderPid
}
identifier! {
    /// The consumer's id of a contract negotiation (`consumerPid`), minted by the consumer.
    ConsumerPid
}
identifier! {
    /// The `@id` of an offer.
    OfferId
}
identifier! {
    /// The `@id` of an agreement, minted by the provider.
    AgreementId
}
identifier! {
    /// The identifier of a dataset: an offer's or an agreement's `target`.
    DatasetId
}
identifier! {
    /// The `@id` of a catalog.
    CatalogId
}
identifier! {
    /// The `@id` of a data service, which a distribution's `accessService` may name.
    ServiceId
}
identifier! {
    /// A participant's identifier in the dataspace: an agreement's `assigner` or `assignee`,
    /// and the identity the caller's authentication established.
    ParticipantId
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_length_emptiness_and_control_characters() {
        assert_eq!(ProviderPid::new(""), Err(IdError::Empty));
        assert_eq!(ProviderPid::new("a\nb"), Err(IdError::Control));
        assert_eq!(ProviderPid::new("x".repeat(257)), Err(IdError::TooLong));
        assert!(ProviderPid::new("x".repeat(256)).is_ok());
        assert!(OfferId::new("urn:uuid:2828282:3dd1add8-4d2d-569e-d634-8394a8836a89").is_ok());
    }

    #[test]
    fn mints_a_version_4_uuid_urn() {
        assert_eq!(mint_urn([0xff; 16]), "urn:uuid:ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(mint_urn([0; 16]), "urn:uuid:00000000-0000-4000-8000-000000000000");
    }
}
