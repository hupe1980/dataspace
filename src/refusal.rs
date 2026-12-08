//! Refusals: what was refused, why, where in the message, and which clause says so.
//!
//! A [`Refusal`] has two audiences. The operator reads its [`Display`](core::fmt::Display)
//! form: code, detail, path and clause. The peer gets [`Refusal::peer_reply`]: a status and
//! a `ContractNegotiationError` or `TransferError` that repeats only what the peer sent, so
//! "does not exist" and "not yours" cannot be told apart `[DSP §8.1.2.3, §10.1.2.3]`.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use core::fmt;

use serde_json::{Map, Value};

use crate::wire::CONTEXT;

/// Where the specification is published: the version this crate implements.
pub const SPEC_URL: &str = "https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/";

/// A clause of the specification: its number and the nearest explicit anchor.
///
/// The number is the section as the published document numbers it. Sections without an
/// anchor of their own link to their nearest ancestor that has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpecRef {
    section: &'static str,
    anchor: &'static str,
}

impl SpecRef {
    pub(crate) const fn new(section: &'static str, anchor: &'static str) -> Self {
        Self { section, anchor }
    }

    /// The section number, for example `8.1.2.1`.
    pub const fn section(self) -> &'static str {
        self.section
    }

    /// The fragment of [`SpecRef::url`], without `#`.
    pub const fn anchor(self) -> &'static str {
        self.anchor
    }

    /// A link into the published specification.
    pub fn url(self) -> String {
        let mut url = String::from(SPEC_URL);
        url.push('#');
        url.push_str(self.anchor);
        url
    }
}

impl fmt::Display for SpecRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[DSP §{}] {}#{}", self.section, SPEC_URL, self.anchor)
    }
}

pub(crate) mod clause {
    use super::SpecRef;
    pub const REQUIREMENTS: SpecRef = SpecRef::new("4.2", "requirements");
    pub const MESSAGES: SpecRef = SpecRef::new("7.2", "negotiation-protocol");
    pub const STATE_MACHINE: SpecRef = SpecRef::new("7.1.2", "negotiation-protocol");
    pub const REQUEST: SpecRef = SpecRef::new("7.2.1", "negotiation-protocol");
    pub const OFFER: SpecRef = SpecRef::new("7.2.2", "negotiation-protocol");
    pub const AGREEMENT: SpecRef = SpecRef::new("7.2.3", "negotiation-protocol");
    pub const VERIFICATION: SpecRef = SpecRef::new("7.2.4", "negotiation-protocol");
    pub const EVENT: SpecRef = SpecRef::new("7.2.5", "negotiation-protocol");
    pub const TERMINATION: SpecRef = SpecRef::new("7.2.6", "negotiation-protocol");
    pub const ACK: SpecRef = SpecRef::new("7.3.1", "negotiation-protocol");
    pub const ERROR: SpecRef = SpecRef::new("7.3.2", "negotiation-protocol");
    pub const TRANSITION_ERRORS: SpecRef = SpecRef::new("8.1.2.1", "negotiation-http");
    pub const NOT_FOUND: SpecRef = SpecRef::new("8.1.2.2", "negotiation-http");
    pub const UNAUTHORIZED: SpecRef = SpecRef::new("8.1.2.3", "negotiation-http");
    pub const REQUEST_INIT: SpecRef = SpecRef::new("8.2.2", "negotiations-request-post");
    pub const OFFER_INIT: SpecRef = SpecRef::new("8.3.3", "negotiations-offers-post");
    pub const QUERY: SpecRef = SpecRef::new("8.2.1", "negotiations-get-provider");
    pub const TRANSFER_STATE_MACHINE: SpecRef = SpecRef::new("9.1.3", "transfer-protocol");
    pub const TRANSFER_MESSAGES: SpecRef = SpecRef::new("9.2", "transfer-protocol");
    pub const TRANSFER_REQUEST: SpecRef = SpecRef::new("9.2.1", "transfer-protocol");
    pub const TRANSFER_START: SpecRef = SpecRef::new("9.2.2", "transfer-protocol");
    pub const TRANSFER_SUSPENSION: SpecRef = SpecRef::new("9.2.3", "transfer-protocol");
    pub const TRANSFER_COMPLETION: SpecRef = SpecRef::new("9.2.4", "transfer-protocol");
    pub const TRANSFER_TERMINATION: SpecRef = SpecRef::new("9.2.5", "transfer-protocol");
    pub const TRANSFER_ACK: SpecRef = SpecRef::new("9.3.1", "transfer-protocol");
    pub const TRANSFER_ERROR: SpecRef = SpecRef::new("9.3.2", "transfer-protocol");
    pub const TRANSFER_TRANSITION_ERRORS: SpecRef = SpecRef::new("10.1.2.1", "transfer-http");
    pub const TRANSFER_NOT_FOUND: SpecRef = SpecRef::new("10.1.2.2", "transfer-http");
    pub const TRANSFER_UNAUTHORIZED: SpecRef = SpecRef::new("10.1.2.3", "transfer-http");
    pub const TRANSFER_QUERY: SpecRef = SpecRef::new("10.2.1", "transfers-get");
    pub const TRANSFER_REQUEST_INIT: SpecRef = SpecRef::new("10.2.2", "transfers-request-post");
    pub const VERSIONS: SpecRef = SpecRef::new("4.3", "exposure-of-dataspace-protocol-versions");
    pub const CATALOG_MESSAGES: SpecRef = SpecRef::new("5.2", "catalog-protocol");
    pub const CATALOG_REQUEST: SpecRef = SpecRef::new("5.2.1", "catalog-protocol");
    pub const DATASET_REQUEST: SpecRef = SpecRef::new("5.2.2", "catalog-protocol");
    pub const CATALOG: SpecRef = SpecRef::new("5.3.1", "catalog-protocol");
    pub const DATASET: SpecRef = SpecRef::new("5.3.2", "catalog-protocol");
    pub const CATALOG_ERROR: SpecRef = SpecRef::new("5.3.3", "catalog-protocol");
    pub const CATALOG_HTTP_ERROR: SpecRef = SpecRef::new("6.1.2", "catalog-http");
    pub const CATALOG_REQUEST_POST: SpecRef = SpecRef::new("6.2.1", "catalog-request-post");
    pub const DATASETS_GET: SpecRef = SpecRef::new("6.2.2", "catalog-datasets-get");
    pub const PAGINATION: SpecRef = SpecRef::new("6.3.1", "catalog-http");
}

/// The protocol a refusal belongs to: it picks the clauses cited and the error body sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Protocol {
    /// Contract negotiation `[DSP §7, §8]`.
    Negotiation,
    /// Transfer process `[DSP §9, §10]`.
    Transfer,
    /// Catalog `[DSP §5, §6]`.
    Catalog,
    /// The version document `[DSP §4.3]`.
    Version,
}

impl Protocol {
    /// The `@type` of the error body: `ContractNegotiationError`, `TransferError`,
    /// `CatalogError` or `VersionsError`.
    pub const fn error_type(self) -> &'static str {
        match self {
            Self::Negotiation => "ContractNegotiationError",
            Self::Transfer => "TransferError",
            Self::Catalog => "CatalogError",
            Self::Version => "VersionsError",
        }
    }
}

/// The stable name of a refusal. [`Code::as_str`] never changes for a variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Code {
    /// The body is longer than [`Limits::max_message_bytes`](crate::Limits).
    TooLarge,
    /// The body is not JSON, nests too deep or repeats a key.
    Json,
    /// `@context` is not exactly the 2025-1 context.
    Context,
    /// `@type` is missing or not a message of the protocol.
    Type,
    /// A field is missing, malformed or forbidden.
    Field,
    /// No process with that id.
    Unknown,
    /// The process exists but is bound to another participant. Rendered to the peer
    /// exactly as [`Code::Unknown`].
    NotOwner,
    /// This role never receives (or sends) this message.
    Direction,
    /// The message is not accepted in the current state.
    Transition,
    /// The process is in a terminal state.
    Terminal,
    /// A message that starts a process reuses the sender's process id with other content.
    PidReused,
    /// The offer differs from the one it must equal.
    OfferMismatch,
    /// A received agreement differs from the offer under negotiation, or names other
    /// parties than the negotiating ones.
    AgreementMismatch,
    /// A transfer request names no agreement this provider finalized with the sender.
    TransferAgreement,
    /// No dataset with that id.
    UnknownDataset,
    /// The dataset exists but is not visible to the requester. Rendered to the peer exactly
    /// as [`Code::UnknownDataset`].
    HiddenDataset,
    /// The catalog request carries a filter expression; none is supported.
    Filter,
    /// The continuation token is not one the provider issues.
    Cursor,
    /// The callback address is not an absolute URL without userinfo, query and fragment.
    CallbackInvalid,
    /// The caller's policy refused the callback address.
    CallbackRefused,
}

impl Code {
    /// Every code, in the order of the refusal index.
    pub const ALL: [Self; 20] = [
        Self::TooLarge,
        Self::Json,
        Self::Context,
        Self::Type,
        Self::Field,
        Self::Unknown,
        Self::NotOwner,
        Self::Direction,
        Self::Transition,
        Self::Terminal,
        Self::PidReused,
        Self::OfferMismatch,
        Self::AgreementMismatch,
        Self::TransferAgreement,
        Self::UnknownDataset,
        Self::HiddenDataset,
        Self::Filter,
        Self::Cursor,
        Self::CallbackInvalid,
        Self::CallbackRefused,
    ];

    /// The stable string form, for logs, metrics and the peer's error body.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "decode.too-large",
            Self::Json => "decode.json",
            Self::Context => "decode.context",
            Self::Type => "decode.type",
            Self::Field => "decode.field",
            Self::Unknown => "process.unknown",
            Self::NotOwner => "process.not-owner",
            Self::Direction => "process.direction",
            Self::Transition => "process.transition",
            Self::Terminal => "process.terminal",
            Self::PidReused => "process.pid-reused",
            Self::OfferMismatch => "negotiation.offer-mismatch",
            Self::AgreementMismatch => "negotiation.agreement-mismatch",
            Self::TransferAgreement => "transfer.agreement",
            Self::UnknownDataset => "catalog.unknown-dataset",
            Self::HiddenDataset => "catalog.hidden-dataset",
            Self::Filter => "catalog.filter",
            Self::Cursor => "catalog.cursor",
            Self::CallbackInvalid => "callback.invalid",
            Self::CallbackRefused => "callback.refused",
        }
    }

    /// The HTTP status for the peer.
    pub const fn status(self) -> u16 {
        match self {
            Self::TooLarge => 413,
            Self::Unknown | Self::NotOwner | Self::UnknownDataset | Self::HiddenDataset => 404,
            Self::PidReused => 409,
            _ => 400,
        }
    }

    /// The clause a refusal with this code cites in `protocol`, unless a more specific one
    /// applies.
    pub const fn spec(self, protocol: Protocol) -> SpecRef {
        // The clause of each protocol, in the order negotiation, transfer, catalog, version.
        const fn pick(protocol: Protocol, clauses: [SpecRef; 4]) -> SpecRef {
            let [negotiation, transfer, catalog, version] = clauses;
            match protocol {
                Protocol::Negotiation => negotiation,
                Protocol::Transfer => transfer,
                Protocol::Catalog => catalog,
                Protocol::Version => version,
            }
        }
        #[allow(clippy::wildcard_imports, reason = "the table names a clause per cell")]
        use clause::*;
        match self {
            Self::TooLarge | Self::Json | Self::Context => {
                pick(protocol, [REQUIREMENTS, REQUIREMENTS, REQUIREMENTS, VERSIONS])
            }
            Self::Type | Self::Field | Self::Direction => {
                pick(protocol, [MESSAGES, TRANSFER_MESSAGES, CATALOG_MESSAGES, VERSIONS])
            }
            Self::Unknown => pick(protocol, [NOT_FOUND, TRANSFER_NOT_FOUND, DATASETS_GET, VERSIONS]),
            Self::NotOwner => pick(protocol, [UNAUTHORIZED, TRANSFER_UNAUTHORIZED, DATASETS_GET, VERSIONS]),
            Self::Transition => {
                pick(protocol, [TRANSITION_ERRORS, TRANSFER_TRANSITION_ERRORS, CATALOG_HTTP_ERROR, VERSIONS])
            }
            Self::Terminal => {
                pick(protocol, [STATE_MACHINE, TRANSFER_STATE_MACHINE, CATALOG_HTTP_ERROR, VERSIONS])
            }
            Self::PidReused => pick(protocol, [REQUEST_INIT, TRANSFER_REQUEST, CATALOG_HTTP_ERROR, VERSIONS]),
            Self::OfferMismatch => REQUEST,
            Self::AgreementMismatch => EVENT,
            Self::TransferAgreement => TRANSFER_REQUEST,
            Self::UnknownDataset | Self::HiddenDataset => DATASETS_GET,
            Self::Filter => CATALOG_REQUEST_POST,
            Self::Cursor => PAGINATION,
            Self::CallbackInvalid | Self::CallbackRefused => {
                pick(protocol, [REQUEST_INIT, TRANSFER_REQUEST_INIT, CATALOG_MESSAGES, VERSIONS])
            }
        }
    }

    /// What the peer reads in `reason`: one fixed sentence, never the internal detail.
    pub const fn peer_reason(self) -> &'static str {
        match self {
            Self::TooLarge => "The message is too large.",
            Self::Json => "The message is not valid JSON.",
            Self::Context => "The message does not use the Dataspace Protocol 2025-1 context.",
            Self::Type => "The message type is not accepted here.",
            Self::Field => "The message has a missing, malformed or forbidden field.",
            Self::Unknown | Self::NotOwner => "The process does not exist.",
            Self::Direction => "This party does not accept this message.",
            Self::Transition => "The message is not accepted in the current state.",
            Self::Terminal => "The process has ended.",
            Self::PidReused => "The process id already names a process with other content.",
            Self::OfferMismatch => "The offer does not match the offer it refers to.",
            Self::AgreementMismatch => "The agreement does not match the negotiation.",
            Self::TransferAgreement => "No agreement allows this transfer.",
            Self::UnknownDataset | Self::HiddenDataset => "The dataset does not exist.",
            Self::Filter => "Filter expressions are not supported.",
            Self::Cursor => "The continuation token is not valid.",
            Self::CallbackInvalid => "The callback address is not a valid URL.",
            Self::CallbackRefused => "The callback address is not accepted.",
        }
    }

    /// The code the peer reads: `process.not-owner` reads as `process.unknown`, and
    /// `catalog.hidden-dataset` as `catalog.unknown-dataset`, so nobody learns what exists.
    #[must_use]
    pub const fn peer_code(self) -> Self {
        match self {
            Self::NotOwner => Self::Unknown,
            Self::HiddenDataset => Self::UnknownDataset,
            other => other,
        }
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An HTTP response for the caller to send: a status and a JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    status: u16,
    body: String,
}

impl Reply {
    pub(crate) fn new(status: u16, body: String) -> Self {
        Self { status, body }
    }

    /// The HTTP status.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The JSON body (`Content-Type: application/json`).
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// A message or an action the crate refused, with everything needed to log it and to
/// answer the peer.
///
/// ```
/// use dataspace::{Limits, negotiation::Message};
/// let refusal = Message::decode(br#"{"@context": [], "@type": "ContractRequestMessage"}"#, &Limits::default())
///     .unwrap_err();
/// assert_eq!(refusal.code().as_str(), "decode.context");
/// assert_eq!(refusal.status(), 400);
/// assert_eq!(refusal.path(), Some("/@context"));
/// assert!(refusal.to_string().contains("[DSP §4.2]"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(Box<Inner>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Inner {
    code: Code,
    spec: SpecRef,
    path: Option<String>,
    detail: String,
    provider_pid: Option<String>,
    consumer_pid: Option<String>,
    protocol: Protocol,
}

impl Refusal {
    pub(crate) fn new(code: Code, detail: impl Into<String>) -> Self {
        Self(Box::new(Inner {
            code,
            spec: code.spec(Protocol::Negotiation),
            path: None,
            detail: detail.into(),
            provider_pid: None,
            consumer_pid: None,
            protocol: Protocol::Negotiation,
        }))
    }

    /// Moves the refusal to `protocol`: the default clause follows, a specific one stays.
    pub(crate) fn within(mut self, protocol: Protocol) -> Self {
        if self.0.spec == self.0.code.spec(self.0.protocol) {
            self.0.spec = self.0.code.spec(protocol);
        }
        self.0.protocol = protocol;
        self
    }

    pub(crate) fn at(mut self, path: impl Into<String>) -> Self {
        self.0.path = Some(path.into());
        self
    }

    pub(crate) fn citing(mut self, spec: SpecRef) -> Self {
        self.0.spec = spec;
        self
    }

    /// Remembers the pids the peer sent, for [`Refusal::peer_reply`].
    pub(crate) fn echoing(mut self, provider: Option<&str>, consumer: Option<&str>) -> Self {
        if self.0.provider_pid.is_none() {
            self.0.provider_pid = provider.map(String::from);
        }
        if self.0.consumer_pid.is_none() {
            self.0.consumer_pid = consumer.map(String::from);
        }
        self
    }

    /// The protocol of the refused message or action.
    pub fn protocol(&self) -> Protocol {
        self.0.protocol
    }

    /// The stable code.
    pub fn code(&self) -> Code {
        self.0.code
    }

    /// The clause of the specification that requires the refusal.
    pub fn spec(&self) -> SpecRef {
        self.0.spec
    }

    /// Where in the message, as a JSON pointer (`/offer/permission/0/action`), if a field is
    /// to blame.
    pub fn path(&self) -> Option<&str> {
        self.0.path.as_deref()
    }

    /// What exactly is wrong, for the operator. Never sent to the peer.
    pub fn detail(&self) -> &str {
        &self.0.detail
    }

    /// The HTTP status for the peer.
    pub fn status(&self) -> u16 {
        self.0.code.status()
    }

    /// The response for the peer: the status and a `ContractNegotiationError` or
    /// `TransferError` with the pids the peer sent, the code and a fixed sentence
    /// `[DSP §7.3.2, §9.3.2]`.
    ///
    /// A pid the peer did not send is left out, although the schema lists both as
    /// required: inventing one would tell the peer something it did not know.
    pub fn peer_reply(&self) -> Reply {
        let code = self.0.code.peer_code();
        let mut body = Map::new();
        body.insert("@context".into(), Value::Array(alloc::vec![CONTEXT.into()]));
        body.insert("@type".into(), self.0.protocol.error_type().into());
        if let Some(pid) = &self.0.provider_pid {
            body.insert("providerPid".into(), pid.as_str().into());
        }
        if let Some(pid) = &self.0.consumer_pid {
            body.insert("consumerPid".into(), pid.as_str().into());
        }
        body.insert("code".into(), code.as_str().into());
        body.insert("reason".into(), Value::Array(alloc::vec![code.peer_reason().into()]));
        Reply::new(code.status(), Value::Object(body).to_string())
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0.code, self.0.detail)?;
        if let Some(path) = &self.0.path {
            write!(f, " (at {path})")?;
        }
        write!(f, " {}", self.0.spec)
    }
}

impl core::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn display_names_code_path_and_clause() {
        let r = Refusal::new(Code::Field, "`action` is missing")
            .at("/offer/permission/0")
            .citing(clause::REQUEST);
        assert_eq!(
            r.to_string(),
            "decode.field: `action` is missing (at /offer/permission/0) [DSP §7.2.1] \
             https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/#negotiation-protocol"
        );
    }

    #[test]
    fn all_lists_every_code_once() {
        // A new variant fails to compile here until it has a place in `Code::ALL`.
        const fn place(c: Code) -> usize {
            match c {
                Code::TooLarge => 0,
                Code::Json => 1,
                Code::Context => 2,
                Code::Type => 3,
                Code::Field => 4,
                Code::Unknown => 5,
                Code::NotOwner => 6,
                Code::Direction => 7,
                Code::Transition => 8,
                Code::Terminal => 9,
                Code::PidReused => 10,
                Code::OfferMismatch => 11,
                Code::AgreementMismatch => 12,
                Code::TransferAgreement => 13,
                Code::UnknownDataset => 14,
                Code::HiddenDataset => 15,
                Code::Filter => 16,
                Code::Cursor => 17,
                Code::CallbackInvalid => 18,
                Code::CallbackRefused => 19,
            }
        }
        for (i, c) in Code::ALL.into_iter().enumerate() {
            assert_eq!(place(c), i, "{c}");
        }
    }

    #[test]
    fn not_owner_renders_as_unknown() {
        let unknown = Refusal::new(Code::Unknown, "no such process").echoing(Some("p"), Some("c"));
        let not_owner = Refusal::new(Code::NotOwner, "bound to someone else").echoing(Some("p"), Some("c"));
        assert_eq!(unknown.peer_reply(), not_owner.peer_reply());
        assert_eq!(not_owner.peer_reply().status(), 404);
        assert!(!not_owner.peer_reply().body().contains("someone"));
    }
}
