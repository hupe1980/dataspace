//! Snapshots: a negotiation as versioned JSON text, for the caller's store.
//!
//! ```text
//! {"v":1,"type":"Negotiation","role":"provider","state":"REQUESTED","revision":1, …}
//! ```
//!
//! Offers and agreements are stored in their wire form, so the snapshot format follows the
//! specification rather than this crate's types. Loading checks the version, the size, every
//! field and the invariants between state and fields; a snapshot that fails is refused, never
//! repaired.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde_json::{Map, Value};

use super::{MessageKind, Negotiation, Outbound, Role, State, Termination};
use crate::callback::CallbackUrl;
use crate::id::ParticipantId;
use crate::policy::{Agreement, MessageOffer};
use crate::refusal::{Refusal, clause};
use crate::time::Timestamp;
use crate::wire::{Fields, parse_strict};

/// The longest snapshot accepted, in bytes: 4 MiB.
pub const SNAPSHOT_MAX_BYTES: usize = 4 << 20;

const VERSION: u64 = 1;

/// Why a snapshot was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotError {
    /// Longer than [`SNAPSHOT_MAX_BYTES`].
    TooLarge,
    /// Not a JSON object, or a key is repeated.
    Json(String),
    /// A version this crate does not read; `None` when `v` is missing.
    Version(Option<u64>),
    /// A field is missing or malformed.
    Field {
        /// Where, as a JSON pointer.
        path: String,
        /// What is wrong.
        detail: String,
    },
    /// The fields contradict each other or the state.
    Invariant(&'static str),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => write!(f, "the snapshot is longer than {SNAPSHOT_MAX_BYTES} bytes"),
            Self::Json(e) => write!(f, "the snapshot is not valid JSON: {e}"),
            Self::Version(Some(v)) => write!(f, "snapshot version {v} is not known"),
            Self::Version(None) => f.write_str("the snapshot has no version"),
            Self::Field { path, detail } => write!(f, "snapshot field {path}: {detail}"),
            Self::Invariant(what) => write!(f, "the snapshot is inconsistent: {what}"),
        }
    }
}

impl core::error::Error for SnapshotError {}

impl From<Refusal> for SnapshotError {
    fn from(r: Refusal) -> Self {
        Self::Field { path: r.path().unwrap_or("/").to_string(), detail: r.detail().to_string() }
    }
}

impl Negotiation {
    /// The negotiation as versioned JSON text: store it under [`Negotiation::local_pid`]
    /// with [`Negotiation::revision`], and index it by [`Negotiation::counterparty`] and
    /// [`Negotiation::peer_pid`] to find it for a retransmitted starting message.
    pub fn to_snapshot(&self) -> String {
        let mut m = Map::new();
        m.insert("role".into(), self.role.as_str().into());
        m.insert("state".into(), self.state.as_str().into());
        if let Some(p) = &self.provider_pid {
            m.insert("providerPid".into(), p.as_str().into());
        }
        if let Some(c) = &self.consumer_pid {
            m.insert("consumerPid".into(), c.as_str().into());
        }
        m.insert("counterparty".into(), self.counterparty.as_str().into());
        m.insert("peerAddress".into(), self.peer_address.as_str().into());
        m.insert("offer".into(), self.offer.to_json());
        m.insert("offeredBy".into(), self.offered_by.as_str().into());
        if let Some(a) = &self.agreement {
            m.insert("agreement".into(), a.to_json());
        }
        if let Some(t) = &self.termination {
            let mut tm = Map::new();
            tm.insert("by".into(), t.by.as_str().into());
            if let Some(code) = &t.code {
                tm.insert("code".into(), code.as_str().into());
            }
            tm.insert("reason".into(), Value::Array(t.reason.iter().map(|r| r.as_str().into()).collect()));
            m.insert("termination".into(), Value::Object(tm));
        }
        if let Some(o) = &self.last_sent {
            let mut om = Map::new();
            om.insert("url".into(), o.url.as_str().into());
            om.insert("body".into(), o.body.as_str().into());
            om.insert("audience".into(), o.audience.as_str().into());
            om.insert("kind".into(), o.kind.as_str().into());
            m.insert("lastSent".into(), Value::Object(om));
        }
        if let Some(kind) = self.last_received {
            m.insert("lastReceived".into(), kind.as_str().into());
        }
        if let Some(id) = &self.last_received_id {
            m.insert("lastReceivedId".into(), id.as_str().into());
        }
        m.insert("revision".into(), self.revision.into());
        m.insert("enteredAt".into(), self.entered_at.unix_millis().into());
        // The version and type first, for whoever reads the store.
        let fields = Value::Object(m).to_string();
        let rest = fields.strip_prefix('{').unwrap_or(&fields);
        format!(r#"{{"v":{VERSION},"type":"Negotiation",{rest}"#)
    }

    /// Reads a snapshot written by [`Negotiation::to_snapshot`].
    ///
    /// # Errors
    ///
    /// [`SnapshotError`] when the text is too long, not JSON, of an unknown version, has a
    /// malformed field, or its fields contradict its state.
    pub fn from_snapshot(text: &str) -> Result<Self, SnapshotError> {
        if text.len() > SNAPSHOT_MAX_BYTES {
            return Err(SnapshotError::TooLarge);
        }
        let value = parse_strict(text.as_bytes()).map_err(SnapshotError::Json)?;
        let Value::Object(map) = &value else {
            return Err(SnapshotError::Json("not an object".into()));
        };
        match map.get("v").map(Value::as_u64) {
            Some(Some(VERSION)) => {}
            Some(v) => return Err(SnapshotError::Version(v)),
            None => return Err(SnapshotError::Version(None)),
        }
        let f = Fields::root(map, clause::MESSAGES);
        if f.string("type")? != "Negotiation" {
            return Err(f.refuse("type", "must be `Negotiation`").into());
        }
        let parsed = |key: &str, ok: Option<()>| -> Result<(), SnapshotError> {
            ok.ok_or_else(|| f.refuse(key, "has an unknown value").into())
        };
        let role = Role::parse(f.string("role")?);
        parsed("role", role.map(|_| ()))?;
        let state = State::parse(f.string("state")?);
        parsed("state", state.map(|_| ()))?;
        let offered_by = Role::parse(f.string("offeredBy")?);
        parsed("offeredBy", offered_by.map(|_| ()))?;
        let (Some(role), Some(state), Some(offered_by)) = (role, state, offered_by) else {
            return Err(SnapshotError::Invariant("unreachable"));
        };
        let peer_address = CallbackUrl::parse(f.string("peerAddress")?)
            .map_err(|e| SnapshotError::from(f.refuse("peerAddress", e)))?;
        let agreement = match f.get("agreement") {
            Some(_) => Some(Agreement::from_json(&f.object("agreement")?)?),
            None => None,
        };
        let termination = match f.get("termination") {
            Some(_) => {
                let t = f.object("termination")?;
                let by = Role::parse(t.string("by")?)
                    .ok_or_else(|| SnapshotError::from(t.refuse("by", "has an unknown value")))?;
                let mut reason = Vec::new();
                for item in t.array("reason")?.into_iter().flatten() {
                    let text = item
                        .as_str()
                        .ok_or_else(|| SnapshotError::from(t.refuse("reason", "must hold strings")))?;
                    reason.push(String::from(text));
                }
                Some(Termination { by, code: t.opt_string("code")?.map(String::from), reason })
            }
            None => None,
        };
        let last_sent = match f.get("lastSent") {
            Some(_) => {
                let o = f.object("lastSent")?;
                Some(Outbound {
                    url: o.string("url")?.into(),
                    body: o.string("body")?.into(),
                    audience: o.id::<ParticipantId>("audience")?,
                    kind: MessageKind::parse(o.string("kind")?)
                        .ok_or_else(|| SnapshotError::from(o.refuse("kind", "has an unknown value")))?,
                })
            }
            None => None,
        };
        let last_received = match f.opt_string("lastReceived")? {
            Some(kind) => Some(
                MessageKind::parse(kind)
                    .ok_or_else(|| SnapshotError::from(f.refuse("lastReceived", "has an unknown value")))?,
            ),
            None => None,
        };
        let number = |key: &str| -> Result<&Value, SnapshotError> {
            f.get(key).ok_or_else(|| f.refuse(key, "is missing").into())
        };
        let revision = number("revision")?
            .as_u64()
            .ok_or_else(|| SnapshotError::from(f.refuse("revision", "must be a whole number")))?;
        let entered_at = number("enteredAt")?
            .as_i64()
            .ok_or_else(|| SnapshotError::from(f.refuse("enteredAt", "must be a whole number")))?;
        let n = Self {
            role,
            state,
            provider_pid: f.opt_id("providerPid")?,
            consumer_pid: f.opt_id("consumerPid")?,
            counterparty: f.id("counterparty")?,
            peer_address,
            offer: MessageOffer::from_json(&f.object("offer")?)?,
            offered_by,
            agreement,
            termination,
            last_sent,
            last_received,
            last_received_id: f.opt_string("lastReceivedId")?.map(String::from),
            revision,
            entered_at: Timestamp::from_unix_millis(entered_at),
        };
        n.check().map_err(SnapshotError::Invariant)?;
        Ok(n)
    }

    /// The invariants every stored negotiation holds.
    fn check(&self) -> Result<(), &'static str> {
        if self.revision == 0 {
            return Err("the revision must be at least 1");
        }
        match self.role {
            Role::Provider if self.provider_pid.is_none() => {
                return Err("a provider always has its providerPid");
            }
            Role::Consumer if self.consumer_pid.is_none() => {
                return Err("a consumer always has its consumerPid");
            }
            _ => {}
        }
        let agreed = matches!(self.state, State::Agreed | State::Verified | State::Finalized);
        if agreed && self.agreement.is_none() {
            return Err("AGREED, VERIFIED and FINALIZED need an agreement");
        }
        if agreed && (self.provider_pid.is_none() || self.consumer_pid.is_none()) {
            return Err("AGREED, VERIFIED and FINALIZED need both process ids");
        }
        if self.last_received.is_some_and(|kind| kind.sender() == Some(self.role)) {
            return Err("lastReceived names a message this role sends");
        }
        if (self.state == State::Terminated) != self.termination.is_some() {
            return Err("a termination is recorded exactly when the state is TERMINATED");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_name_what_is_wrong() {
        assert_eq!(Negotiation::from_snapshot(r#"{"v":2}"#), Err(SnapshotError::Version(Some(2))));
        assert_eq!(Negotiation::from_snapshot("{}"), Err(SnapshotError::Version(None)));
        assert!(matches!(Negotiation::from_snapshot(r#"{"v":1,"v":1}"#), Err(SnapshotError::Json(_))));
        let e = Negotiation::from_snapshot(r#"{"v":1,"type":"Negotiation","role":"judge"}"#).unwrap_err();
        assert_eq!(
            e,
            SnapshotError::Field { path: "/role".into(), detail: "`role` has an unknown value".into() }
        );
        assert!(alloc::format!("{e}").contains("/role"));
    }
}
