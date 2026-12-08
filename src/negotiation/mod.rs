//! Contract negotiation `[DSP §7]`: one pure step per message.
//!
//! Every function here takes the stored [`Negotiation`] (or none), one inbound message or one
//! local decision, and a [`Ctx`], and returns a [`Step`]: the next negotiation, the
//! transitions taken, the reply to the inbound request and the message to send. The caller
//! stores [`Step::next`], then calls [`Step::persisted`] to reach what must be sent:
//!
//! ```compile_fail,E0599
//! # fn f(step: dataspace::negotiation::Step) {
//! let _ = step.outbound(); // not before persisted()
//! # }
//! ```
//!
//! Which message moves which state is one table, [`TABLE`], transcribed from `[DSP §7.1.2]`
//! with termination from every non-terminal state `[DSP §7.2.6]`. Everything outside it is
//! refused with `process.transition`.

mod machine;
mod message;
mod pending;
mod snapshot;
mod table;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub use crate::{Ctx, Reason, Role};
pub use machine::{offer, query, receive, request};
pub use message::{
    AgreementVerification, ContractAgreement, ContractOffer, ContractRequest, EventType, Message,
    NegotiationAck, NegotiationError, NegotiationEvent, NegotiationTermination,
};
pub use pending::{
    AcceptedDecision, AgreementDecision, OfferDecision, Pending, RequestDecision, VerifiedDecision,
};
pub use snapshot::{SNAPSHOT_MAX_BYTES, SnapshotError};
pub use table::{Row, TABLE, lookup};

use crate::callback::CallbackUrl;
use crate::id::{ConsumerPid, ParticipantId, ProviderPid};
use crate::participant::Participant;
use crate::policy::{Agreement, MessageOffer};
use crate::refusal::Reply;
use crate::time::Timestamp;

/// The states of a contract negotiation `[DSP §7.1.1]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    /// The consumer has requested an agreement based on an offer.
    Requested,
    /// The provider has sent an offer.
    Offered,
    /// The consumer has accepted the provider's latest offer.
    Accepted,
    /// The provider has sent an agreement.
    Agreed,
    /// The consumer has verified the agreement.
    Verified,
    /// The provider has finalized the agreement. Terminal.
    Finalized,
    /// Either party has ended the negotiation. Terminal.
    Terminated,
}

impl State {
    /// All seven, in the order of the specification.
    pub const ALL: [Self; 7] = [
        Self::Requested,
        Self::Offered,
        Self::Accepted,
        Self::Agreed,
        Self::Verified,
        Self::Finalized,
        Self::Terminated,
    ];

    /// The wire form, for example `REQUESTED`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "REQUESTED",
            Self::Offered => "OFFERED",
            Self::Accepted => "ACCEPTED",
            Self::Agreed => "AGREED",
            Self::Verified => "VERIFIED",
            Self::Finalized => "FINALIZED",
            Self::Terminated => "TERMINATED",
        }
    }

    /// The state with this wire form.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|st| st.as_str() == s)
    }

    /// FINALIZED and TERMINATED: nothing follows them.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Finalized | Self::Terminated)
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The seven negotiation messages, with the two event types told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MessageKind {
    /// `ContractRequestMessage`.
    Request,
    /// `ContractOfferMessage`.
    Offer,
    /// `ContractAgreementMessage`.
    Agreement,
    /// `ContractAgreementVerificationMessage`.
    Verification,
    /// `ContractNegotiationEventMessage` with `ACCEPTED`.
    Accepted,
    /// `ContractNegotiationEventMessage` with `FINALIZED`.
    Finalized,
    /// `ContractNegotiationTerminationMessage`.
    Termination,
}

impl MessageKind {
    /// All seven.
    pub const ALL: [Self; 7] = [
        Self::Request,
        Self::Offer,
        Self::Agreement,
        Self::Verification,
        Self::Accepted,
        Self::Finalized,
        Self::Termination,
    ];

    /// Who sends it; `None` for termination, which both may send.
    pub const fn sender(self) -> Option<Role> {
        match self {
            Self::Request | Self::Verification | Self::Accepted => Some(Role::Consumer),
            Self::Offer | Self::Agreement | Self::Finalized => Some(Role::Provider),
            Self::Termination => None,
        }
    }

    /// A short name for logs: `request`, `offer`, `agreement`, `verification`, `accepted`,
    /// `finalized`, `termination`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Offer => "offer",
            Self::Agreement => "agreement",
            Self::Verification => "verification",
            Self::Accepted => "accepted",
            Self::Finalized => "finalized",
            Self::Termination => "termination",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

impl fmt::Display for MessageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a transition happened: a message this party received or sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cause {
    /// The peer's message was accepted.
    Received(MessageKind),
    /// This party produced the message.
    Sent(MessageKind),
}

/// One state change, for the caller's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Transition {
    /// The state before; `None` when the step created the negotiation.
    pub from: Option<State>,
    /// The state after.
    pub to: State,
    /// What moved it.
    pub cause: Cause,
}

/// An inbound message and the participant the caller authenticated as its sender.
#[derive(Debug)]
pub struct Inbound<'a> {
    /// Who sent it.
    pub from: &'a Participant,
    /// What was sent.
    pub message: Message,
}

/// A message to send: POST [`Outbound::body`] to [`Outbound::url`] with a token for
/// [`Outbound::audience`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outbound {
    url: String,
    body: String,
    audience: ParticipantId,
    kind: MessageKind,
}

impl Outbound {
    /// Where to POST.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The JSON body.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// The participant the message is for: scope the request's token to it.
    pub fn audience(&self) -> &ParticipantId {
        &self.audience
    }

    /// Which message it is.
    pub fn kind(&self) -> MessageKind {
        self.kind
    }
}

/// Why a negotiation ended, as this party records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Termination {
    by: Role,
    code: Option<String>,
    reason: Vec<String>,
}

impl Termination {
    /// Which side ended it.
    pub fn by(&self) -> Role {
        self.by
    }

    /// The code the terminating side gave, if any.
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// The reasons the terminating side gave.
    pub fn reason(&self) -> &[String] {
        &self.reason
    }
}

/// A consumer starts a negotiation: [`request`].
#[derive(Debug, Clone)]
pub struct Request {
    /// The offer, usually taken from the provider's catalogue.
    pub offer: MessageOffer,
    /// The provider's participant id.
    pub provider: ParticipantId,
    /// The provider's protocol base address.
    pub provider_address: CallbackUrl,
    /// Where the provider calls this consumer back.
    pub callback: CallbackUrl,
}

/// A provider starts a negotiation: [`offer`].
#[derive(Debug, Clone)]
pub struct Offer {
    /// The offer.
    pub offer: MessageOffer,
    /// The consumer's participant id.
    pub consumer: ParticipantId,
    /// The consumer's protocol base address.
    pub consumer_address: CallbackUrl,
    /// Where the consumer calls this provider back.
    pub callback: CallbackUrl,
}

/// One contract negotiation as one party sees it. An immutable value: every change is a new
/// value from a [`Step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiation {
    pub(crate) role: Role,
    pub(crate) state: State,
    pub(crate) provider_pid: Option<ProviderPid>,
    pub(crate) consumer_pid: Option<ConsumerPid>,
    pub(crate) counterparty: ParticipantId,
    pub(crate) peer_address: CallbackUrl,
    pub(crate) offer: MessageOffer,
    pub(crate) offered_by: Role,
    pub(crate) agreement: Option<Agreement>,
    pub(crate) termination: Option<Termination>,
    pub(crate) last_sent: Option<Outbound>,
    pub(crate) last_received: Option<MessageKind>,
    pub(crate) last_received_id: Option<String>,
    pub(crate) revision: u64,
    pub(crate) entered_at: Timestamp,
}

impl Negotiation {
    /// This party's side.
    pub fn role(&self) -> Role {
        self.role
    }

    /// The current state.
    pub fn state(&self) -> State {
        self.state
    }

    /// The provider's process id; `None` only for a consumer that has not yet heard from
    /// the provider.
    pub fn provider_pid(&self) -> Option<&ProviderPid> {
        self.provider_pid.as_ref()
    }

    /// The consumer's process id; `None` only for a provider that offered first and has not
    /// yet heard from the consumer.
    pub fn consumer_pid(&self) -> Option<&ConsumerPid> {
        self.consumer_pid.as_ref()
    }

    /// The id this party issued: the key to store the negotiation under.
    pub fn local_pid(&self) -> Option<&str> {
        match self.role {
            Role::Provider => self.provider_pid.as_ref().map(ProviderPid::as_str),
            Role::Consumer => self.consumer_pid.as_ref().map(ConsumerPid::as_str),
        }
    }

    /// The id the peer issued: with [`Negotiation::counterparty`], the key under which a
    /// message that starts a negotiation finds it again ([`Lookup::Peer`](crate::wire::Lookup)).
    pub fn peer_pid(&self) -> Option<&str> {
        match self.role {
            Role::Provider => self.consumer_pid.as_ref().map(ConsumerPid::as_str),
            Role::Consumer => self.provider_pid.as_ref().map(ProviderPid::as_str),
        }
    }

    /// The participant on the other side; every inbound message must come from it.
    pub fn counterparty(&self) -> &ParticipantId {
        &self.counterparty
    }

    /// Where this party sends: the provider's base address, or the consumer's callback.
    pub fn peer_address(&self) -> &CallbackUrl {
        &self.peer_address
    }

    /// The offer under discussion: the last one sent or received.
    pub fn offer(&self) -> &MessageOffer {
        &self.offer
    }

    /// Who made [`Negotiation::offer`].
    pub fn offered_by(&self) -> Role {
        self.offered_by
    }

    /// The agreement, from AGREED on.
    pub fn agreement(&self) -> Option<&Agreement> {
        self.agreement.as_ref()
    }

    /// Why it ended, once TERMINATED.
    pub fn termination(&self) -> Option<&Termination> {
        self.termination.as_ref()
    }

    /// The last message this party produced, to send again until the peer acknowledges it.
    pub fn retransmit(&self) -> Option<&Outbound> {
        self.last_sent.as_ref()
    }

    /// 1 at creation, plus one per step that changes something: compare-and-swap on it when
    /// storing.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// When the current state was entered, as [`Ctx::now`] said.
    pub fn entered_at(&self) -> Timestamp {
        self.entered_at
    }
}

/// The result of one step. Store [`Step::next`] first, then call [`Step::persisted`].
#[derive(Debug, Clone)]
#[must_use = "a step changes nothing until it is stored and its messages are sent"]
pub struct Step {
    pub(crate) next: Negotiation,
    pub(crate) transitions: Vec<Transition>,
    pub(crate) reply: Option<Reply>,
    pub(crate) outbound: Option<Outbound>,
    pub(crate) changed: bool,
}

impl Step {
    /// The negotiation to store. Its revision is the stored one plus one (1 when new), or
    /// the stored one when the step [changed](Step::changed) nothing.
    pub fn next(&self) -> &Negotiation {
        &self.next
    }

    /// Whether [`Step::next`] differs from the stored negotiation. `false` for a
    /// retransmitted message and for an acknowledgement that teaches nothing new: skip the
    /// store write, then call [`Step::persisted`] and send the reply as usual.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The transitions this step took, in order: none for an acknowledgement, two when a
    /// provider receives a verification and finalizes.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// Confirms that [`Step::next`] is stored (or, when it [changed](Step::changed) nothing,
    /// that there was nothing to store); only now are the reply and the outbound
    /// message reachable.
    pub fn persisted(self) -> Committed {
        Committed {
            next: self.next,
            transitions: self.transitions,
            reply: self.reply,
            outbound: self.outbound,
        }
    }
}

/// A stored step: what to answer and what to send.
#[derive(Debug, Clone)]
pub struct Committed {
    next: Negotiation,
    transitions: Vec<Transition>,
    reply: Option<Reply>,
    outbound: Option<Outbound>,
}

impl Committed {
    /// The HTTP response to the inbound request, when the step answered one.
    pub fn reply(&self) -> Option<&Reply> {
        self.reply.as_ref()
    }

    /// The message to POST, when the step produced one.
    pub fn outbound(&self) -> Option<&Outbound> {
        self.outbound.as_ref()
    }

    /// The stored negotiation.
    pub fn negotiation(&self) -> &Negotiation {
        &self.next
    }

    /// The transitions the step took.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }
}
