//! Contract negotiation messages in the compact JSON-LD form of the 2025-1 context.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Map, Value};

use super::{MessageKind, Role, State};
use crate::callback::CallbackUrl;
use crate::id::{ConsumerPid, ProviderPid};
use crate::policy::{Agreement, MessageOffer};
use crate::refusal::{Code, Protocol, Refusal, SpecRef, clause};
use crate::wire::{CONTEXT, Fields, Keys, Limits, Lookup, callback, echoing, read};

fn spec_of(ty: &str) -> Option<SpecRef> {
    Some(match ty {
        "ContractRequestMessage" => clause::REQUEST,
        "ContractOfferMessage" => clause::OFFER,
        "ContractAgreementMessage" => clause::AGREEMENT,
        "ContractAgreementVerificationMessage" => clause::VERIFICATION,
        "ContractNegotiationEventMessage" => clause::EVENT,
        "ContractNegotiationTerminationMessage" => clause::TERMINATION,
        "ContractNegotiation" => clause::ACK,
        "ContractNegotiationError" => clause::ERROR,
        _ => return None,
    })
}

/// A contract negotiation message, or one of the two response bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Message {
    /// `ContractRequestMessage`, consumer → provider `[DSP §7.2.1]`.
    Request(ContractRequest),
    /// `ContractOfferMessage`, provider → consumer `[DSP §7.2.2]`.
    Offer(ContractOffer),
    /// `ContractAgreementMessage`, provider → consumer `[DSP §7.2.3]`.
    Agreement(ContractAgreement),
    /// `ContractAgreementVerificationMessage`, consumer → provider `[DSP §7.2.4]`.
    Verification(AgreementVerification),
    /// `ContractNegotiationEventMessage` `[DSP §7.2.5]`.
    Event(NegotiationEvent),
    /// `ContractNegotiationTerminationMessage` `[DSP §7.2.6]`.
    Termination(NegotiationTermination),
    /// `ContractNegotiation`, the acknowledgement of a message `[DSP §7.3.1]`.
    Ack(NegotiationAck),
    /// `ContractNegotiationError`, the refusal of a message `[DSP §7.3.2]`.
    Error(NegotiationError),
}

/// `ContractRequestMessage`: a consumer starts a negotiation or answers an offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractRequest {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// Absent when the message starts a negotiation.
    pub provider_pid: Option<ProviderPid>,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The offer the consumer would accept.
    pub offer: MessageOffer,
    /// Where the provider calls the consumer back; required when the message starts a
    /// negotiation.
    pub callback_address: Option<CallbackUrl>,
}

/// `ContractOfferMessage`: a provider starts a negotiation or answers a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractOffer {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// Absent when the message starts a negotiation.
    pub consumer_pid: Option<ConsumerPid>,
    /// The provider's offer.
    pub offer: MessageOffer,
    /// Where the consumer calls the provider back; required when the message starts a
    /// negotiation.
    pub callback_address: Option<CallbackUrl>,
}

/// `ContractAgreementMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractAgreement {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The agreement.
    pub agreement: Agreement,
}

/// `ContractAgreementVerificationMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgreementVerification {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
}

/// The event of a [`NegotiationEvent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventType {
    /// The consumer accepts the provider's offer.
    Accepted,
    /// The provider finalizes the agreement.
    Finalized,
}

impl EventType {
    /// The wire form.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "ACCEPTED",
            Self::Finalized => "FINALIZED",
        }
    }
}

/// `ContractNegotiationEventMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationEvent {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// What happened.
    pub event: EventType,
}

/// `ContractNegotiationTerminationMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationTermination {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The sender's code, if any.
    pub code: Option<String>,
    /// The sender's reasons; an item that is not a string is kept as its JSON text.
    pub reason: Vec<String>,
}

/// `ContractNegotiation`: the acknowledgement, with the state the sender is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationAck {
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The acknowledging party's state.
    pub state: State,
}

/// `ContractNegotiationError`: the peer refused a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationError {
    /// The provider's process id, if the peer sent it.
    pub provider_pid: Option<ProviderPid>,
    /// The consumer's process id, if the peer sent it.
    pub consumer_pid: Option<ConsumerPid>,
    /// The peer's code, if any.
    pub code: Option<String>,
    /// The peer's reasons; an item that is not a string is kept as its JSON text.
    pub reason: Vec<String>,
}

impl Message {
    /// Reads one inbound body as a contract negotiation message ([`wire`](crate::wire)
    /// lists what it refuses).
    ///
    /// # Errors
    ///
    /// A [`Refusal`] with a `decode.*` or `callback.invalid` code, the path of the offending
    /// field and the clause that requires it.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let (value, spec) = read(body, *limits, Protocol::Negotiation, spec_of, Keys::Strict)?;
        let Value::Object(map) = &value else {
            return Err(Refusal::new(Code::Json, "the body is not a JSON object"));
        };
        let ty = map.get("@type").and_then(Value::as_str).unwrap_or_default();
        Self::fields(ty, &Fields::root(map, spec)).map_err(|r| echoing(map, r))
    }

    fn fields(ty: &str, f: &Fields<'_>) -> Result<Self, Refusal> {
        Ok(match ty {
            "ContractRequestMessage" => {
                let provider_pid = f.opt_id("providerPid")?;
                let callback_address = callback(f, "callbackAddress", clause::REQUEST_INIT)?;
                if provider_pid.is_none() && callback_address.is_none() {
                    return Err(f.refuse(
                        "callbackAddress",
                        "is missing; a request without `providerPid` starts a negotiation and needs one",
                    ));
                }
                Self::Request(ContractRequest {
                    id: f.opt_string("@id")?.map(String::from),
                    provider_pid,
                    consumer_pid: f.id("consumerPid")?,
                    offer: MessageOffer::from_json(&f.object("offer")?)?,
                    callback_address,
                })
            }
            "ContractOfferMessage" => {
                let consumer_pid = f.opt_id("consumerPid")?;
                let callback_address = callback(f, "callbackAddress", clause::OFFER_INIT)?;
                if consumer_pid.is_none() && callback_address.is_none() {
                    return Err(f.refuse(
                        "callbackAddress",
                        "is missing; an offer without `consumerPid` starts a negotiation and needs one",
                    ));
                }
                Self::Offer(ContractOffer {
                    id: f.opt_string("@id")?.map(String::from),
                    provider_pid: f.id("providerPid")?,
                    consumer_pid,
                    offer: MessageOffer::from_json(&f.object("offer")?)?,
                    callback_address,
                })
            }
            "ContractAgreementMessage" => Self::Agreement(ContractAgreement {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
                agreement: Agreement::from_json(&f.object("agreement")?)?,
            }),
            "ContractAgreementVerificationMessage" => Self::Verification(AgreementVerification {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
            }),
            "ContractNegotiationEventMessage" => {
                let event = match f.string("eventType")? {
                    "ACCEPTED" => EventType::Accepted,
                    "FINALIZED" => EventType::Finalized,
                    other => {
                        return Err(f.refuse(
                            "eventType",
                            format_args!("is `{other}`, expected `ACCEPTED` or `FINALIZED`"),
                        ));
                    }
                };
                Self::Event(NegotiationEvent {
                    id: f.opt_string("@id")?.map(String::from),
                    provider_pid: f.id("providerPid")?,
                    consumer_pid: f.id("consumerPid")?,
                    event,
                })
            }
            "ContractNegotiationTerminationMessage" => Self::Termination(NegotiationTermination {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
                code: f.opt_string("code")?.map(String::from),
                reason: f.reasons("reason")?,
            }),
            "ContractNegotiation" => {
                let raw = f.string("state")?;
                let state = State::parse(raw)
                    .ok_or_else(|| f.refuse("state", format_args!("`{raw}` is not a state")))?;
                Self::Ack(NegotiationAck {
                    provider_pid: f.id("providerPid")?,
                    consumer_pid: f.id("consumerPid")?,
                    state,
                })
            }
            _ => Self::Error(NegotiationError {
                provider_pid: f.opt_id("providerPid")?,
                consumer_pid: f.opt_id("consumerPid")?,
                code: f.opt_string("code")?.map(String::from),
                reason: f.reasons("reason")?,
            }),
        })
    }

    /// The compact JSON-LD body.
    pub fn encode(&self) -> String {
        let mut m = Map::new();
        m.insert("@context".into(), Value::Array(alloc::vec![CONTEXT.into()]));
        m.insert("@type".into(), self.type_term().into());
        if let Some(id) = self.id() {
            m.insert("@id".into(), id.into());
        }
        let mut pids = |p: Option<&ProviderPid>, c: Option<&ConsumerPid>| {
            if let Some(p) = p {
                m.insert("providerPid".into(), p.as_str().into());
            }
            if let Some(c) = c {
                m.insert("consumerPid".into(), c.as_str().into());
            }
        };
        match self {
            Self::Request(r) => pids(r.provider_pid.as_ref(), Some(&r.consumer_pid)),
            Self::Offer(o) => pids(Some(&o.provider_pid), o.consumer_pid.as_ref()),
            Self::Agreement(a) => pids(Some(&a.provider_pid), Some(&a.consumer_pid)),
            Self::Verification(v) => pids(Some(&v.provider_pid), Some(&v.consumer_pid)),
            Self::Event(e) => pids(Some(&e.provider_pid), Some(&e.consumer_pid)),
            Self::Termination(t) => pids(Some(&t.provider_pid), Some(&t.consumer_pid)),
            Self::Ack(a) => pids(Some(&a.provider_pid), Some(&a.consumer_pid)),
            Self::Error(e) => pids(e.provider_pid.as_ref(), e.consumer_pid.as_ref()),
        }
        match self {
            Self::Request(ContractRequest { offer, callback_address, .. })
            | Self::Offer(ContractOffer { offer, callback_address, .. }) => {
                m.insert("offer".into(), offer.to_json());
                if let Some(cb) = callback_address {
                    m.insert("callbackAddress".into(), cb.as_str().into());
                }
            }
            Self::Agreement(a) => {
                m.insert("agreement".into(), a.agreement.to_json());
            }
            Self::Verification(_) => {}
            Self::Event(e) => {
                m.insert("eventType".into(), e.event.as_str().into());
            }
            Self::Termination(NegotiationTermination { code, reason, .. })
            | Self::Error(NegotiationError { code, reason, .. }) => {
                if let Some(code) = code {
                    m.insert("code".into(), code.as_str().into());
                }
                if !reason.is_empty() {
                    m.insert(
                        "reason".into(),
                        Value::Array(reason.iter().map(|r| r.as_str().into()).collect()),
                    );
                }
            }
            Self::Ack(a) => {
                m.insert("state".into(), a.state.as_str().into());
            }
        }
        Value::Object(m).to_string()
    }

    /// The `@type` term.
    pub const fn type_term(&self) -> &'static str {
        match self {
            Self::Request(_) => "ContractRequestMessage",
            Self::Offer(_) => "ContractOfferMessage",
            Self::Agreement(_) => "ContractAgreementMessage",
            Self::Verification(_) => "ContractAgreementVerificationMessage",
            Self::Event(_) => "ContractNegotiationEventMessage",
            Self::Termination(_) => "ContractNegotiationTerminationMessage",
            Self::Ack(_) => "ContractNegotiation",
            Self::Error(_) => "ContractNegotiationError",
        }
    }

    /// Which negotiation message this is; `None` for the two response bodies.
    pub const fn kind(&self) -> Option<MessageKind> {
        Some(match self {
            Self::Request(_) => MessageKind::Request,
            Self::Offer(_) => MessageKind::Offer,
            Self::Agreement(_) => MessageKind::Agreement,
            Self::Verification(_) => MessageKind::Verification,
            Self::Event(NegotiationEvent { event: EventType::Accepted, .. }) => MessageKind::Accepted,
            Self::Event(NegotiationEvent { event: EventType::Finalized, .. }) => MessageKind::Finalized,
            Self::Termination(_) => MessageKind::Termination,
            Self::Ack(_) | Self::Error(_) => return None,
        })
    }

    /// The message's `@id`, if the sender gave one.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Request(r) => r.id.as_deref(),
            Self::Offer(o) => o.id.as_deref(),
            Self::Agreement(a) => a.id.as_deref(),
            Self::Verification(v) => v.id.as_deref(),
            Self::Event(e) => e.id.as_deref(),
            Self::Termination(t) => t.id.as_deref(),
            Self::Ack(_) | Self::Error(_) => None,
        }
    }

    /// The `providerPid`, if the message carries one.
    pub fn provider_pid(&self) -> Option<&ProviderPid> {
        match self {
            Self::Request(r) => r.provider_pid.as_ref(),
            Self::Offer(o) => Some(&o.provider_pid),
            Self::Agreement(a) => Some(&a.provider_pid),
            Self::Verification(v) => Some(&v.provider_pid),
            Self::Event(e) => Some(&e.provider_pid),
            Self::Termination(t) => Some(&t.provider_pid),
            Self::Ack(a) => Some(&a.provider_pid),
            Self::Error(e) => e.provider_pid.as_ref(),
        }
    }

    /// The `consumerPid`, if the message carries one.
    pub fn consumer_pid(&self) -> Option<&ConsumerPid> {
        match self {
            Self::Request(r) => Some(&r.consumer_pid),
            Self::Offer(o) => o.consumer_pid.as_ref(),
            Self::Agreement(a) => Some(&a.consumer_pid),
            Self::Verification(v) => Some(&v.consumer_pid),
            Self::Event(e) => Some(&e.consumer_pid),
            Self::Termination(t) => Some(&t.consumer_pid),
            Self::Ack(a) => Some(&a.consumer_pid),
            Self::Error(e) => e.consumer_pid.as_ref(),
        }
    }

    /// How `receiver` finds the stored negotiation this message is for.
    ///
    /// ```
    /// use dataspace::{Limits, Lookup, Role, negotiation::Message};
    /// let body = br#"{"@context":["https://w3id.org/dspace/2025/1/context.jsonld"],
    ///   "@type":"ContractRequestMessage","consumerPid":"urn:uuid:c1",
    ///   "offer":{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1",
    ///            "permission":[{"action":"use"}]},
    ///   "callbackAddress":"https://consumer.example/dsp"}"#;
    /// let message = Message::decode(body, &Limits::default())?;
    /// // No providerPid: a starting request. Look for one already stored for this sender
    /// // and this consumerPid (a retransmission); pass none to `receive` if there is none.
    /// assert_eq!(message.lookup(Role::Provider), Some(Lookup::Peer("urn:uuid:c1")));
    /// # Ok::<(), dataspace::Refusal>(())
    /// ```
    pub fn lookup(&self, receiver: Role) -> Option<Lookup<'_>> {
        match (receiver, self) {
            (Role::Provider, Self::Request(ContractRequest { provider_pid: None, consumer_pid, .. })) => {
                Some(Lookup::Peer(consumer_pid.as_str()))
            }
            (Role::Consumer, Self::Offer(ContractOffer { consumer_pid: None, provider_pid, .. })) => {
                Some(Lookup::Peer(provider_pid.as_str()))
            }
            (Role::Provider, _) => self.provider_pid().map(|p| Lookup::Local(p.as_str())),
            (Role::Consumer, _) => self.consumer_pid().map(|c| Lookup::Local(c.as_str())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn decode(s: &str) -> Result<Message, Refusal> {
        Message::decode(s.as_bytes(), &Limits::default())
    }

    #[test]
    fn repeated_keys_are_refused_at_any_depth() {
        let r = decode(r#"{"@context":"x","@context":"y"}"#).unwrap_err();
        assert_eq!(r.code(), Code::Json);
        let r = decode(r#"{"a":{"b":1,"b":2}}"#).unwrap_err();
        assert_eq!(r.code(), Code::Json);
        assert!(r.detail().contains("`b` is repeated"), "{r}");
    }

    #[test]
    fn deep_nesting_is_refused() {
        let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert_eq!(decode(&deep).unwrap_err().code(), Code::Json);
    }
}
