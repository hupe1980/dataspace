//! Transfer process messages in the compact JSON-LD form of the 2025-1 context.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde_json::{Map, Value};

use super::{MessageKind, State};
use crate::Role;
use crate::callback::CallbackUrl;
use crate::id::{AgreementId, ConsumerPid, ProviderPid};
use crate::refusal::{Code, Protocol, Refusal, SpecRef, clause};
use crate::secret::Secret;
use crate::wire::{CONTEXT, Fields, Keys, Limits, Lookup, callback, echoing, read};

fn spec_of(ty: &str) -> Option<SpecRef> {
    Some(match ty {
        "TransferRequestMessage" => clause::TRANSFER_REQUEST,
        "TransferStartMessage" => clause::TRANSFER_START,
        "TransferSuspensionMessage" => clause::TRANSFER_SUSPENSION,
        "TransferCompletionMessage" => clause::TRANSFER_COMPLETION,
        "TransferTerminationMessage" => clause::TRANSFER_TERMINATION,
        "TransferProcess" => clause::TRANSFER_ACK,
        "TransferError" => clause::TRANSFER_ERROR,
        _ => return None,
    })
}

/// A transfer process message, or one of the two response bodies.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Message {
    /// `TransferRequestMessage`, consumer → provider `[DSP §9.2.1]`.
    Request(TransferRequest),
    /// `TransferStartMessage`: the provider starts, either side resumes `[DSP §9.2.2]`.
    Start(TransferStart),
    /// `TransferSuspensionMessage` `[DSP §9.2.3]`.
    Suspension(TransferNotice),
    /// `TransferCompletionMessage` `[DSP §9.2.4]`.
    Completion(TransferCompletion),
    /// `TransferTerminationMessage` `[DSP §9.2.5]`.
    Termination(TransferNotice),
    /// `TransferProcess`, the acknowledgement of a message `[DSP §9.3.1]`.
    Ack(TransferAck),
    /// `TransferError`, the refusal of a message `[DSP §9.3.2]`.
    Error(TransferError),
}

/// `TransferRequestMessage`: a consumer asks for a transfer under an agreement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRequest {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The agreement the transfer is under.
    pub agreement_id: AgreementId,
    /// The distribution format, for example `HttpData-PULL`.
    pub format: String,
    /// Where the provider pushes the data; absent for a pull transfer.
    pub data_address: Option<DataAddress>,
    /// Where the provider calls the consumer back.
    pub callback_address: CallbackUrl,
}

/// `TransferStartMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferStart {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// For a pull transfer: where the consumer reads the data.
    pub data_address: Option<DataAddress>,
}

/// `TransferSuspensionMessage` or `TransferTerminationMessage`: a state change with an
/// optional code and reasons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferNotice {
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

/// `TransferCompletionMessage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferCompletion {
    /// The message's `@id`, if the sender gave one. A message with another id is another
    /// message, never a copy of this one.
    pub id: Option<String>,
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
}

/// `TransferProcess`: the acknowledgement, with the state the sender is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferAck {
    /// The provider's process id.
    pub provider_pid: ProviderPid,
    /// The consumer's process id.
    pub consumer_pid: ConsumerPid,
    /// The acknowledging party's state.
    pub state: State,
}

/// `TransferError`: the peer refused a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferError {
    /// The provider's process id, if the peer sent it.
    pub provider_pid: Option<ProviderPid>,
    /// The consumer's process id, if the peer sent it.
    pub consumer_pid: Option<ConsumerPid>,
    /// The peer's code, if any.
    pub code: Option<String>,
    /// The peer's reasons.
    pub reason: Vec<String>,
}

/// Where data is pushed to or pulled from `[DSP §9.2.1, §9.2.2]`.
///
/// Every property value is a [`Secret`]: an `authorization` token is the common case, and the
/// crate does not guess which other properties carry credentials.
///
/// ```
/// use dataspace::{Secret, transfer::DataAddress};
/// let address = DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
///     .with_endpoint("https://provider.example/data/42")
///     .with_property("authorization", Secret::new("TOKEN-ABCDEFG"))
///     .with_property("authType", Secret::new("bearer"));
/// assert_eq!(address.property("authorization").map(Secret::expose), Some("TOKEN-ABCDEFG"));
/// assert!(!format!("{address:?}").contains("TOKEN"));
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct DataAddress {
    endpoint_type: String,
    endpoint: Option<String>,
    properties: Vec<EndpointProperty>,
}

/// One `EndpointProperty` of a [`DataAddress`].
#[derive(Clone, PartialEq, Eq)]
pub struct EndpointProperty {
    name: String,
    value: Secret,
}

impl EndpointProperty {
    /// The property's name, for example `authorization`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The property's value.
    pub fn value(&self) -> &Secret {
        &self.value
    }
}

impl fmt::Debug for EndpointProperty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EndpointProperty").field("name", &self.name).field("value", &self.value).finish()
    }
}

impl fmt::Debug for DataAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataAddress")
            .field("endpoint_type", &self.endpoint_type)
            .field("endpoint", &self.endpoint)
            .field("properties", &self.properties)
            .finish()
    }
}

impl DataAddress {
    /// An address of `endpoint_type`, for example `https://w3id.org/idsa/v4.1/HTTP`.
    pub fn new(endpoint_type: impl Into<String>) -> Self {
        Self { endpoint_type: endpoint_type.into(), endpoint: None, properties: Vec::new() }
    }

    /// With an endpoint.
    #[must_use]
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    /// With one more endpoint property.
    #[must_use]
    pub fn with_property(mut self, name: impl Into<String>, value: Secret) -> Self {
        self.properties.push(EndpointProperty { name: name.into(), value });
        self
    }

    /// The kind of transport.
    pub fn endpoint_type(&self) -> &str {
        &self.endpoint_type
    }

    /// The endpoint, if the transport has one.
    pub fn endpoint(&self) -> Option<&str> {
        self.endpoint.as_deref()
    }

    /// Every endpoint property, in order.
    pub fn properties(&self) -> &[EndpointProperty] {
        &self.properties
    }

    /// The first property called `name`.
    pub fn property(&self, name: &str) -> Option<&Secret> {
        self.properties.iter().find(|p| p.name == name).map(|p| &p.value)
    }

    pub(crate) fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("DataAddress")?;
        let endpoint_type = f.string("endpointType")?.into();
        let endpoint = f.opt_string("endpoint")?.map(String::from);
        let mut properties = Vec::new();
        if let Some(items) = f.array("endpointProperties")? {
            if items.is_empty() {
                return Err(f.refuse("endpointProperties", "must not be empty when present"));
            }
            for (i, item) in items.iter().enumerate() {
                let p = f.object_at(&alloc::format!("endpointProperties/{i}"), item)?;
                p.type_is("EndpointProperty")?;
                properties.push(EndpointProperty {
                    name: p.string("name")?.into(),
                    value: Secret::new(p.string("value")?),
                });
            }
        }
        Ok(Self { endpoint_type, endpoint, properties })
    }

    /// The wire form; `redact` replaces every property value.
    pub(crate) fn to_json(&self, redact: bool) -> Value {
        let mut m = Map::new();
        m.insert("@type".into(), "DataAddress".into());
        m.insert("endpointType".into(), self.endpoint_type.as_str().into());
        if let Some(e) = &self.endpoint {
            m.insert("endpoint".into(), e.as_str().into());
        }
        if !self.properties.is_empty() {
            let props = self
                .properties
                .iter()
                .map(|p| {
                    let mut pm = Map::new();
                    pm.insert("@type".into(), "EndpointProperty".into());
                    pm.insert("name".into(), p.name.as_str().into());
                    pm.insert("value".into(), if redact { "[redacted]" } else { p.value.expose() }.into());
                    Value::Object(pm)
                })
                .collect();
            m.insert("endpointProperties".into(), Value::Array(props));
        }
        Value::Object(m)
    }
}

impl Message {
    /// Reads one inbound body as a transfer process message ([`wire`](crate::wire) lists what
    /// it refuses).
    ///
    /// # Errors
    ///
    /// A [`Refusal`] with a `decode.*` or `callback.invalid` code, the path of the offending
    /// field and the clause that requires it.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let (value, spec) = read(body, *limits, Protocol::Transfer, spec_of, Keys::Strict)?;
        let Value::Object(map) = &value else {
            return Err(Refusal::new(Code::Json, "the body is not a JSON object").within(Protocol::Transfer));
        };
        let ty = map.get("@type").and_then(Value::as_str).unwrap_or_default();
        Self::fields(ty, &Fields::root(map, spec)).map_err(|r| echoing(map, r.within(Protocol::Transfer)))
    }

    fn fields(ty: &str, f: &Fields<'_>) -> Result<Self, Refusal> {
        let notice = |f: &Fields<'_>| -> Result<TransferNotice, Refusal> {
            Ok(TransferNotice {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
                code: f.opt_string("code")?.map(String::from),
                reason: f.reasons("reason")?,
            })
        };
        let address = |f: &Fields<'_>| -> Result<Option<DataAddress>, Refusal> {
            match f.get("dataAddress") {
                Some(_) => Ok(Some(DataAddress::from_json(&f.object("dataAddress")?)?)),
                None => Ok(None),
            }
        };
        Ok(match ty {
            "TransferRequestMessage" => {
                let format = f.string("format")?;
                if format.is_empty() {
                    return Err(f.refuse("format", "must not be empty"));
                }
                let callback_address = callback(f, "callbackAddress", clause::TRANSFER_REQUEST_INIT)?
                    .ok_or_else(|| f.refuse("callbackAddress", "is missing"))?;
                Self::Request(TransferRequest {
                    id: f.opt_string("@id")?.map(String::from),
                    consumer_pid: f.id("consumerPid")?,
                    agreement_id: f.id("agreementId")?,
                    format: format.into(),
                    data_address: address(f)?,
                    callback_address,
                })
            }
            "TransferStartMessage" => Self::Start(TransferStart {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
                data_address: address(f)?,
            }),
            "TransferSuspensionMessage" => Self::Suspension(notice(f)?),
            "TransferCompletionMessage" => Self::Completion(TransferCompletion {
                id: f.opt_string("@id")?.map(String::from),
                provider_pid: f.id("providerPid")?,
                consumer_pid: f.id("consumerPid")?,
            }),
            "TransferTerminationMessage" => Self::Termination(notice(f)?),
            "TransferProcess" => {
                let raw = f.string("state")?;
                let state = State::parse(raw)
                    .ok_or_else(|| f.refuse("state", format_args!("`{raw}` is not a state")))?;
                Self::Ack(TransferAck {
                    provider_pid: f.id("providerPid")?,
                    consumer_pid: f.id("consumerPid")?,
                    state,
                })
            }
            _ => Self::Error(TransferError {
                provider_pid: f.opt_id("providerPid")?,
                consumer_pid: f.opt_id("consumerPid")?,
                code: f.opt_string("code")?.map(String::from),
                reason: f.reasons("reason")?,
            }),
        })
    }

    /// The compact JSON-LD body, with every endpoint property value.
    pub fn encode(&self) -> String {
        self.to_json().to_string()
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@context".into(), Value::Array(alloc::vec![CONTEXT.into()]));
        m.insert("@type".into(), self.type_term().into());
        if let Some(id) = self.id() {
            m.insert("@id".into(), id.into());
        }
        if let Some(p) = self.provider_pid() {
            m.insert("providerPid".into(), p.as_str().into());
        }
        if let Some(c) = self.consumer_pid() {
            m.insert("consumerPid".into(), c.as_str().into());
        }
        let mut reasons = |code: &Option<String>, reason: &[String]| {
            if let Some(code) = code {
                m.insert("code".into(), code.as_str().into());
            }
            if !reason.is_empty() {
                m.insert("reason".into(), Value::Array(reason.iter().map(|r| r.as_str().into()).collect()));
            }
        };
        match self {
            Self::Suspension(n) | Self::Termination(n) => reasons(&n.code, &n.reason),
            Self::Error(e) => reasons(&e.code, &e.reason),
            _ => {}
        }
        match self {
            Self::Request(r) => {
                m.insert("agreementId".into(), r.agreement_id.as_str().into());
                m.insert("format".into(), r.format.as_str().into());
                if let Some(a) = &r.data_address {
                    m.insert("dataAddress".into(), a.to_json(false));
                }
                m.insert("callbackAddress".into(), r.callback_address.as_str().into());
            }
            Self::Start(s) => {
                if let Some(a) = &s.data_address {
                    m.insert("dataAddress".into(), a.to_json(false));
                }
            }
            Self::Ack(a) => {
                m.insert("state".into(), a.state.as_str().into());
            }
            _ => {}
        }
        Value::Object(m)
    }

    /// The `@type` term.
    pub const fn type_term(&self) -> &'static str {
        match self {
            Self::Request(_) => "TransferRequestMessage",
            Self::Start(_) => "TransferStartMessage",
            Self::Suspension(_) => "TransferSuspensionMessage",
            Self::Completion(_) => "TransferCompletionMessage",
            Self::Termination(_) => "TransferTerminationMessage",
            Self::Ack(_) => "TransferProcess",
            Self::Error(_) => "TransferError",
        }
    }

    /// Which transfer message this is; `None` for the two response bodies.
    pub const fn kind(&self) -> Option<MessageKind> {
        Some(match self {
            Self::Request(_) => MessageKind::Request,
            Self::Start(_) => MessageKind::Start,
            Self::Suspension(_) => MessageKind::Suspension,
            Self::Completion(_) => MessageKind::Completion,
            Self::Termination(_) => MessageKind::Termination,
            Self::Ack(_) | Self::Error(_) => return None,
        })
    }

    /// The message's `@id`, if the sender gave one.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Request(r) => r.id.as_deref(),
            Self::Start(s) => s.id.as_deref(),
            Self::Suspension(n) | Self::Termination(n) => n.id.as_deref(),
            Self::Completion(c) => c.id.as_deref(),
            Self::Ack(_) | Self::Error(_) => None,
        }
    }

    /// The `providerPid`, if the message carries one.
    pub fn provider_pid(&self) -> Option<&ProviderPid> {
        match self {
            Self::Request(_) => None,
            Self::Start(s) => Some(&s.provider_pid),
            Self::Suspension(n) | Self::Termination(n) => Some(&n.provider_pid),
            Self::Completion(c) => Some(&c.provider_pid),
            Self::Ack(a) => Some(&a.provider_pid),
            Self::Error(e) => e.provider_pid.as_ref(),
        }
    }

    /// The `consumerPid`, if the message carries one.
    pub fn consumer_pid(&self) -> Option<&ConsumerPid> {
        match self {
            Self::Request(r) => Some(&r.consumer_pid),
            Self::Start(s) => Some(&s.consumer_pid),
            Self::Suspension(n) | Self::Termination(n) => Some(&n.consumer_pid),
            Self::Completion(c) => Some(&c.consumer_pid),
            Self::Ack(a) => Some(&a.consumer_pid),
            Self::Error(e) => e.consumer_pid.as_ref(),
        }
    }

    /// The agreement a request names: find the negotiation that holds it and pass it as
    /// [`Inbound::negotiation`](super::Inbound::negotiation).
    pub fn agreement_id(&self) -> Option<&AgreementId> {
        match self {
            Self::Request(r) => Some(&r.agreement_id),
            _ => None,
        }
    }

    /// How `receiver` finds the stored transfer this message is for. A request always
    /// starts a transfer: [`Lookup::Peer`] with the consumer's process id.
    pub fn lookup(&self, receiver: Role) -> Option<Lookup<'_>> {
        match (receiver, self) {
            (Role::Provider, Self::Request(r)) => Some(Lookup::Peer(r.consumer_pid.as_str())),
            (Role::Provider, _) => self.provider_pid().map(|p| Lookup::Local(p.as_str())),
            (Role::Consumer, _) => self.consumer_pid().map(|c| Lookup::Local(c.as_str())),
        }
    }
}
