//! Snapshots: a transfer as versioned JSON text, for the caller's store.
//!
//! ```text
//! {"v":1,"type":"TransferProcess","role":"provider","state":"STARTED","revision":2, …}
//! ```
//!
//! The full snapshot holds the data address with its token, so the store must be treated as
//! the secret it holds. [`Transfer::to_snapshot_redacted`] writes one without any property
//! value or message body, for logs and bug reports; it cannot be loaded back.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Map, Value};

use super::{DataAddress, MessageKind, Notice, Outbound, Role, State, Transfer};
use crate::callback::CallbackUrl;
use crate::id::ParticipantId;
use crate::negotiation::{SNAPSHOT_MAX_BYTES, SnapshotError};
use crate::refusal::clause;
use crate::time::Timestamp;
use crate::wire::{Fields, parse_strict};

const VERSION: u64 = 1;
const TYPE: &str = "TransferProcess";

fn notice_json(n: &Notice) -> Value {
    let mut m = Map::new();
    m.insert("by".into(), n.by.as_str().into());
    if let Some(code) = &n.code {
        m.insert("code".into(), code.as_str().into());
    }
    m.insert("reason".into(), Value::Array(n.reason.iter().map(|r| r.as_str().into()).collect()));
    Value::Object(m)
}

fn notice_from(f: &Fields<'_>, key: &str) -> Result<Option<Notice>, SnapshotError> {
    if f.get(key).is_none() {
        return Ok(None);
    }
    let t = f.object(key)?;
    let by = Role::parse(t.string("by")?)
        .ok_or_else(|| SnapshotError::from(t.refuse("by", "has an unknown value")))?;
    let mut reason = Vec::new();
    for item in t.array("reason")?.into_iter().flatten() {
        let text =
            item.as_str().ok_or_else(|| SnapshotError::from(t.refuse("reason", "must hold strings")))?;
        reason.push(String::from(text));
    }
    Ok(Some(Notice { by, code: t.opt_string("code")?.map(String::from), reason }))
}

impl Transfer {
    /// The transfer as versioned JSON text, token included: store it under
    /// [`Transfer::local_pid`] with [`Transfer::revision`], and index it by
    /// [`Transfer::counterparty`] and [`Transfer::peer_pid`] to find it for a repeated request.
    pub fn to_snapshot(&self) -> String {
        self.snapshot(false)
    }

    /// The snapshot without data-address property values or message bodies, for logs and bug
    /// reports. [`Transfer::from_snapshot`] refuses it.
    pub fn to_snapshot_redacted(&self) -> String {
        self.snapshot(true)
    }

    fn snapshot(&self, redact: bool) -> String {
        let mut m = Map::new();
        if redact {
            m.insert("redacted".into(), true.into());
        }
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
        m.insert("agreementId".into(), self.agreement_id.as_str().into());
        m.insert("target".into(), self.target.as_str().into());
        m.insert("format".into(), self.format.as_str().into());
        m.insert("push".into(), self.push.into());
        if let Some(a) = &self.data_address {
            m.insert("dataAddress".into(), a.to_json(redact));
        }
        if let Some(n) = &self.suspension {
            m.insert("suspension".into(), notice_json(n));
        }
        if let Some(n) = &self.termination {
            m.insert("termination".into(), notice_json(n));
        }
        if let Some(o) = &self.last_sent {
            let mut om = Map::new();
            om.insert("url".into(), o.url.as_str().into());
            om.insert("body".into(), if redact { "[redacted]" } else { o.body.as_str() }.into());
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
        let fields = Value::Object(m).to_string();
        let rest = fields.strip_prefix('{').unwrap_or(&fields);
        format!(r#"{{"v":{VERSION},"type":"{TYPE}",{rest}"#)
    }

    /// Reads a snapshot written by [`Transfer::to_snapshot`].
    ///
    /// # Errors
    ///
    /// [`SnapshotError`] when the text is too long, not JSON, of an unknown version, redacted,
    /// has a malformed field, or its fields contradict its state.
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
        let f = Fields::root(map, clause::TRANSFER_MESSAGES);
        if f.string("type")? != TYPE {
            return Err(f.refuse("type", format_args!("must be `{TYPE}`")).into());
        }
        if f.get("redacted").is_some() {
            return Err(SnapshotError::Invariant("a redacted snapshot holds no tokens and cannot be loaded"));
        }
        let unknown = |key: &str| SnapshotError::from(f.refuse(key, "has an unknown value"));
        let role = Role::parse(f.string("role")?).ok_or_else(|| unknown("role"))?;
        let state = State::parse(f.string("state")?).ok_or_else(|| unknown("state"))?;
        let peer_address = CallbackUrl::parse(f.string("peerAddress")?)
            .map_err(|e| SnapshotError::from(f.refuse("peerAddress", e)))?;
        let push = match f.get("push") {
            Some(Value::Bool(b)) => *b,
            _ => return Err(f.refuse("push", "must be true or false").into()),
        };
        let data_address = match f.get("dataAddress") {
            Some(_) => Some(DataAddress::from_json(&f.object("dataAddress")?)?),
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
            Some(kind) => Some(MessageKind::parse(kind).ok_or_else(|| unknown("lastReceived"))?),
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
        let format = f.string("format")?;
        let t = Self {
            role,
            state,
            provider_pid: f.opt_id("providerPid")?,
            consumer_pid: f.opt_id("consumerPid")?,
            counterparty: f.id("counterparty")?,
            peer_address,
            agreement_id: f.id("agreementId")?,
            target: f.id("target")?,
            format: format.into(),
            push,
            data_address,
            suspension: notice_from(&f, "suspension")?,
            termination: notice_from(&f, "termination")?,
            last_sent,
            last_received,
            last_received_id: f.opt_string("lastReceivedId")?.map(String::from),
            revision,
            entered_at: Timestamp::from_unix_millis(entered_at),
        };
        t.check().map_err(SnapshotError::Invariant)?;
        Ok(t)
    }

    /// The invariants every stored transfer holds.
    fn check(&self) -> Result<(), &'static str> {
        if self.revision == 0 {
            return Err("the revision must be at least 1");
        }
        if self.format.is_empty() {
            return Err("the format must not be empty");
        }
        match self.role {
            Role::Provider if self.provider_pid.is_none() => {
                return Err("a provider always has its providerPid");
            }
            _ if self.consumer_pid.is_none() => return Err("a transfer always has the consumerPid"),
            _ => {}
        }
        let begun = matches!(self.state, State::Started | State::Suspended | State::Completed);
        if begun && self.provider_pid.is_none() {
            return Err("STARTED, SUSPENDED and COMPLETED need both process ids");
        }
        if begun && self.data_address.is_none() {
            return Err("a started transfer has a data address");
        }
        if self.push && self.data_address.is_none() {
            return Err("a push transfer has the consumer's data address");
        }
        if self.last_received.is_some_and(|kind| kind.sender() == Some(self.role)) {
            return Err("lastReceived names a message this role sends");
        }
        if (self.state == State::Suspended) != self.suspension.is_some() {
            return Err("a suspension is recorded exactly when the state is SUSPENDED");
        }
        if (self.state == State::Terminated) != self.termination.is_some() {
            return Err("a termination is recorded exactly when the state is TERMINATED");
        }
        Ok(())
    }
}
