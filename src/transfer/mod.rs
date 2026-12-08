//! Transfer process `[DSP §9]`: one pure step per message, as for the negotiation.
//!
//! A transfer starts from a FINALIZED negotiation: the consumer passes its own to
//! [`request`], the provider passes the one the request's agreement names as
//! [`Inbound::negotiation`]. Every function takes the stored [`Transfer`] (or none), one
//! inbound message or one local action, and a [`Ctx`], and returns a [`Step`]. The caller
//! stores [`Step::next`], then calls [`Step::persisted`] to reach what must be sent.
//!
//! Which message moves which state is one table, [`TABLE`], transcribed from the state
//! machine of `[DSP §9.1.3]`. Everything outside it is refused with `process.transition`.
//!
//! Data-address property values — the token a consumer reads data with — are
//! [`Secret`](crate::Secret)s: no `Debug` output of this module shows them, and
//! [`Transfer::to_snapshot_redacted`] writes a snapshot without them.

mod machine;
mod message;
mod pending;
mod snapshot;
mod table;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub use crate::negotiation::SnapshotError;
pub use crate::{Ctx, Reason, Role};
pub use machine::{query, receive, request};
pub use message::{
    DataAddress, EndpointProperty, Message, TransferAck, TransferCompletion, TransferError, TransferNotice,
    TransferRequest, TransferStart,
};
pub use pending::{Pending, StartDecision};
pub use table::{Row, TABLE, lookup};

use crate::callback::CallbackUrl;
use crate::id::{AgreementId, ConsumerPid, DatasetId, ParticipantId, ProviderPid};
use crate::negotiation::Negotiation;
use crate::participant::Participant;
use crate::refusal::Reply;
use crate::time::Timestamp;

/// The states of a transfer process `[DSP §9.1.2]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum State {
    /// The consumer has requested a transfer.
    Requested,
    /// The data is moving or can be read.
    Started,
    /// Either party has paused the transfer.
    Suspended,
    /// Either party has completed the transfer. Terminal.
    Completed,
    /// Either party has ended the transfer. Terminal.
    Terminated,
}

impl State {
    /// All five, in the order of the specification.
    pub const ALL: [Self; 5] =
        [Self::Requested, Self::Started, Self::Suspended, Self::Completed, Self::Terminated];

    /// The wire form, for example `STARTED`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Requested => "REQUESTED",
            Self::Started => "STARTED",
            Self::Suspended => "SUSPENDED",
            Self::Completed => "COMPLETED",
            Self::Terminated => "TERMINATED",
        }
    }

    /// The state with this wire form.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|st| st.as_str() == s)
    }

    /// COMPLETED and TERMINATED: nothing follows them.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Terminated)
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The five transfer messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MessageKind {
    /// `TransferRequestMessage`.
    Request,
    /// `TransferStartMessage`: a start, or a resume.
    Start,
    /// `TransferSuspensionMessage`.
    Suspension,
    /// `TransferCompletionMessage`.
    Completion,
    /// `TransferTerminationMessage`.
    Termination,
}

impl MessageKind {
    /// All five.
    pub const ALL: [Self; 5] =
        [Self::Request, Self::Start, Self::Suspension, Self::Completion, Self::Termination];

    /// Who sends it; `None` for the four both may send.
    pub const fn sender(self) -> Option<Role> {
        match self {
            Self::Request => Some(Role::Consumer),
            Self::Start | Self::Suspension | Self::Completion | Self::Termination => None,
        }
    }

    /// A short name for logs: `request`, `start`, `suspension`, `completion`, `termination`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Start => "start",
            Self::Suspension => "suspension",
            Self::Completion => "completion",
            Self::Termination => "termination",
        }
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The last segment of the endpoint the message is posted to `[DSP §10]`.
    const fn segment(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Start => "start",
            Self::Suspension => "suspension",
            Self::Completion => "completion",
            Self::Termination => "termination",
        }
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
    /// The state before; `None` when the step created the transfer.
    pub from: Option<State>,
    /// The state after.
    pub to: State,
    /// What moved it.
    pub cause: Cause,
}

/// An inbound message, the participant the caller authenticated as its sender, and — for a
/// request that starts a transfer — the negotiation its agreement comes from.
#[derive(Debug)]
pub struct Inbound<'a> {
    /// Who sent it.
    pub from: &'a Participant,
    /// What was sent.
    pub message: Message,
    /// For a request: the stored negotiation whose agreement [`Message::agreement_id`] names,
    /// or `None` when there is none. Ignored for every other message.
    pub negotiation: Option<&'a Negotiation>,
}

/// A message to send: POST [`Outbound::body`] to [`Outbound::url`] with a token for
/// [`Outbound::audience`].
///
/// Its `Debug` output shows the body's length, not the body: a start carries the token the
/// consumer reads data with.
#[derive(Clone, PartialEq, Eq)]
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

    /// The JSON body, with every data-address property value.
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

impl fmt::Debug for Outbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outbound")
            .field("url", &self.url)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .field("audience", &self.audience)
            .field("kind", &self.kind)
            .finish()
    }
}

/// Who suspended or ended a transfer, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    by: Role,
    code: Option<String>,
    reason: Vec<String>,
}

impl Notice {
    /// Which side sent it.
    pub fn by(&self) -> Role {
        self.by
    }

    /// The code that side gave, if any.
    pub fn code(&self) -> Option<&str> {
        self.code.as_deref()
    }

    /// The reasons that side gave.
    pub fn reason(&self) -> &[String] {
        &self.reason
    }
}

/// A consumer starts a transfer: [`request`].
#[derive(Debug, Clone)]
pub struct Request<'a> {
    /// The consumer's own FINALIZED negotiation: the agreement, the provider and its address
    /// come from it.
    pub negotiation: &'a Negotiation,
    /// The distribution format, for example `HttpData-PULL`.
    pub format: String,
    /// `Some` for a push transfer: where the provider sends the data. `None` for pull.
    pub data_address: Option<DataAddress>,
    /// Where the provider calls this consumer back.
    pub callback: CallbackUrl,
}

/// One transfer process as one party sees it. An immutable value: every change is a new
/// value from a [`Step`]. Its `Debug` output never shows a data-address property value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transfer {
    pub(crate) role: Role,
    pub(crate) state: State,
    pub(crate) provider_pid: Option<ProviderPid>,
    pub(crate) consumer_pid: Option<ConsumerPid>,
    pub(crate) counterparty: ParticipantId,
    pub(crate) peer_address: CallbackUrl,
    pub(crate) agreement_id: AgreementId,
    pub(crate) target: DatasetId,
    pub(crate) format: String,
    pub(crate) push: bool,
    pub(crate) data_address: Option<DataAddress>,
    pub(crate) suspension: Option<Notice>,
    pub(crate) termination: Option<Notice>,
    pub(crate) last_sent: Option<Outbound>,
    pub(crate) last_received: Option<MessageKind>,
    pub(crate) last_received_id: Option<String>,
    pub(crate) revision: u64,
    pub(crate) entered_at: Timestamp,
}

impl Transfer {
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

    /// The consumer's process id; always known.
    pub fn consumer_pid(&self) -> Option<&ConsumerPid> {
        self.consumer_pid.as_ref()
    }

    /// The id this party issued: the key to store the transfer under.
    pub fn local_pid(&self) -> Option<&str> {
        match self.role {
            Role::Provider => self.provider_pid.as_ref().map(ProviderPid::as_str),
            Role::Consumer => self.consumer_pid.as_ref().map(ConsumerPid::as_str),
        }
    }

    /// The id the peer issued: with [`Transfer::counterparty`], the key under which a
    /// repeated request finds the transfer again ([`Lookup::Peer`](crate::wire::Lookup)).
    pub fn peer_pid(&self) -> Option<&str> {
        match self.role {
            Role::Provider => self.consumer_pid.as_ref().map(ConsumerPid::as_str),
            Role::Consumer => self.provider_pid.as_ref().map(ProviderPid::as_str),
        }
    }

    /// The participant on the other side: the negotiation's counterparty.
    pub fn counterparty(&self) -> &ParticipantId {
        &self.counterparty
    }

    /// Where this party sends: the provider's base address, or the consumer's callback.
    pub fn peer_address(&self) -> &CallbackUrl {
        &self.peer_address
    }

    /// The agreement the transfer is under.
    pub fn agreement_id(&self) -> &AgreementId {
        &self.agreement_id
    }

    /// The dataset, from the agreement: never from the request.
    pub fn target(&self) -> &DatasetId {
        &self.target
    }

    /// The distribution format the consumer asked for.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// Whether the provider pushes the data (the request carried an address) rather than the
    /// consumer pulling it.
    pub fn is_push(&self) -> bool {
        self.push
    }

    /// Push: the consumer's address, where the provider sends the data. Pull: the
    /// provider's address from its latest start, where the consumer reads it.
    pub fn data_address(&self) -> Option<&DataAddress> {
        self.data_address.as_ref()
    }

    /// Who suspended the transfer and why, while SUSPENDED.
    pub fn suspension(&self) -> Option<&Notice> {
        self.suspension.as_ref()
    }

    /// Why it ended, once TERMINATED.
    pub fn termination(&self) -> Option<&Notice> {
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
    pub(crate) next: Transfer,
    pub(crate) transitions: Vec<Transition>,
    pub(crate) reply: Option<Reply>,
    pub(crate) outbound: Option<Outbound>,
    pub(crate) changed: bool,
}

impl Step {
    /// The transfer to store. Its revision is the stored one plus one (1 when new), or the
    /// stored one when the step [changed](Step::changed) nothing.
    pub fn next(&self) -> &Transfer {
        &self.next
    }

    /// Whether [`Step::next`] differs from the stored transfer. `false` for a retransmitted
    /// message and for an acknowledgement that teaches nothing new: skip the store write,
    /// then call [`Step::persisted`] and send the reply (and a repeated start) as usual.
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// The transitions this step took, in order.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// Confirms that [`Step::next`] is stored (or that there was nothing to store); only now
    /// are the reply and the outbound message reachable.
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
    next: Transfer,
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

    /// The stored transfer.
    pub fn transfer(&self) -> &Transfer {
        &self.next
    }

    /// The transitions the step took.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }
}
