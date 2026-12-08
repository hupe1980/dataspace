//! What both protocols share: the roles, the caller's context, the reasons a party gives.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::callback::CallbackUrl;
use crate::id::ParticipantId;
use crate::time::Timestamp;

/// The side of a negotiation or transfer a party is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// Offers datasets and issues agreements.
    Provider,
    /// Requests datasets and verifies agreements.
    Consumer,
}

impl Role {
    /// Both roles.
    pub const ALL: [Self; 2] = [Self::Provider, Self::Consumer];

    /// The other side.
    #[must_use]
    pub const fn peer(self) -> Self {
        match self {
            Self::Provider => Self::Consumer,
            Self::Consumer => Self::Provider,
        }
    }

    /// `provider` or `consumer`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Consumer => "consumer",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == s)
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Everything a step needs from the caller: plain data and one policy.
pub struct Ctx<'a> {
    /// The current time; stamps agreements and when a state was entered.
    pub now: Timestamp,
    /// Fresh random bytes for every call: 0..16 mint a process id, 16..32 an agreement id.
    pub entropy: [u8; 32],
    /// This connector's participant id: the assigner of the agreements it issues.
    pub local: &'a ParticipantId,
    /// Whether to admit a callback address a peer names to start a negotiation.
    /// [`callback::https_only`](crate::callback::https_only) is the policy to start from.
    pub callbacks: &'a dyn Fn(&CallbackUrl) -> bool,
}

impl fmt::Debug for Ctx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ctx").field("now", &self.now).field("local", &self.local).finish_non_exhaustive()
    }
}

/// The code and reasons this party sends when it terminates or suspends.
///
/// ```
/// use dataspace::Reason;
/// let reason = Reason::new("License model does not fit.").with_code("99");
/// # let _ = reason;
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reason {
    pub(crate) code: Option<String>,
    pub(crate) reason: Vec<String>,
}

impl Reason {
    /// One human-readable reason.
    pub fn new(text: impl Into<String>) -> Self {
        Self { code: None, reason: alloc::vec![text.into()] }
    }

    /// No explanation, which the specification allows.
    pub fn none() -> Self {
        Self::default()
    }

    /// Adds a code.
    #[must_use]
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }
}
