//! A consumer and a provider in memory, connected by a queue you control.
//!
//! [`Pair`] plays both connectors as a caller of this crate would: it stores every
//! negotiation and transfer as a snapshot with compare-and-swap on the revision, sends what
//! a committed step says to send, and delivers messages and replies when you say so — in
//! order with [`Pair::deliver_all`], or in any order with [`Pair::deliver`]. Time advances
//! one second per action; entropy is a counter, so runs are reproducible.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};

use crate::callback::{CallbackUrl, https_only};
use crate::id::{ConsumerPid, ParticipantId, ProviderPid};
use crate::negotiation::{self, Ctx, Inbound, Negotiation, Role, SnapshotError, Step, Transition};
use crate::participant::Participant;
use crate::policy::MessageOffer;
use crate::refusal::{Protocol, Refusal, Reply};
use crate::time::Timestamp;
use crate::transfer::{self, DataAddress, Transfer};
use crate::wire::{Limits, Lookup};

/// What went wrong in the pair.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A party refused a message or an action.
    Refused(Refusal),
    /// The store already holds a newer revision: the step was computed from a stale value.
    Conflict {
        /// The revision in the store.
        stored: u64,
        /// The revision the step would have written.
        attempted: u64,
    },
    /// No stored negotiation under that id, or no delivery at that index.
    NotFound,
    /// A stored snapshot did not load.
    Snapshot(SnapshotError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(r) => write!(f, "refused: {r}"),
            Self::Conflict { stored, attempted } => {
                write!(f, "conflict: the store holds revision {stored}, the step writes {attempted}")
            }
            Self::NotFound => f.write_str("not found"),
            Self::Snapshot(e) => write!(f, "snapshot: {e}"),
        }
    }
}

impl core::error::Error for Error {}

impl From<Refusal> for Error {
    fn from(r: Refusal) -> Self {
        Self::Refused(r)
    }
}

impl From<SnapshotError> for Error {
    fn from(e: SnapshotError) -> Self {
        Self::Snapshot(e)
    }
}

/// A message or a reply on its way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    to: Role,
    protocol: Protocol,
    status: Option<u16>,
    url: Option<String>,
    body: String,
}

impl Delivery {
    /// Who receives it.
    pub fn to(&self) -> Role {
        self.to
    }

    /// The protocol it belongs to.
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// Whether it is the HTTP response to a message (rather than a message).
    pub fn is_reply(&self) -> bool {
        self.status.is_some()
    }

    /// The HTTP status of a reply; `None` for a message.
    pub fn status(&self) -> Option<u16> {
        self.status
    }

    /// Where a message is sent; `None` for a reply.
    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    /// The JSON body.
    pub fn body(&self) -> &str {
        &self.body
    }
}

struct Party {
    id: ParticipantId,
    address: CallbackUrl,
    store: BTreeMap<String, (u64, String)>,
    transfers: BTreeMap<String, (u64, String)>,
}

/// A consumer and a provider in memory.
///
/// ```
/// use dataspace::{policy::{MessageOffer, Rule}, negotiation::{Pending, State}, testing::Pair};
/// let offer = MessageOffer::new("urn:offer:1".parse()?, "urn:dataset:1".parse()?).permit(Rule::new("use"));
/// let mut pair = Pair::new();
/// let cpid = pair.consumer_requests(offer.clone())?;
/// pair.deliver_all()?;
/// let ppid = pair.consumer(&cpid)?.provider_pid().cloned().ok_or(dataspace::testing::Error::NotFound)?;
/// pair.provider_acts(&ppid, |n, ctx| match n.pending() {
///     Some(Pending::Request(d)) => d.agree(&offer, ctx),
///     _ => unreachable!(),
/// })?;
/// pair.deliver_all()?;
/// assert_eq!(pair.consumer(&cpid)?.state(), State::Agreed);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Pair {
    consumer: Party,
    provider: Party,
    in_flight: Vec<Delivery>,
    log: Vec<(Role, Transition)>,
    now: Timestamp,
    counter: u64,
}

impl Default for Pair {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pair")
            .field("in_flight", &self.in_flight)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

// Constants of this module: checked by every test that builds a pair.
#[allow(clippy::expect_used)]
fn participant(raw: &str) -> ParticipantId {
    ParticipantId::new(raw).expect("a valid constant participant id")
}

#[allow(clippy::expect_used)]
fn address(raw: &str) -> CallbackUrl {
    CallbackUrl::parse(raw).expect("a valid constant address")
}

impl Pair {
    /// A consumer `did:web:consumer.example` at `https://consumer.example/dsp` and a provider
    /// `did:web:provider.example` at `https://provider.example/dsp`, at
    /// 2026-01-01T00:00:00Z, both with the [`https_only`] callback policy.
    pub fn new() -> Self {
        Self {
            consumer: Party {
                id: participant("did:web:consumer.example"),
                address: address("https://consumer.example/dsp"),
                store: BTreeMap::new(),
                transfers: BTreeMap::new(),
            },
            provider: Party {
                id: participant("did:web:provider.example"),
                address: address("https://provider.example/dsp"),
                store: BTreeMap::new(),
                transfers: BTreeMap::new(),
            },
            in_flight: Vec::new(),
            log: Vec::new(),
            now: Timestamp::from_unix_millis(1_767_225_600_000),
            counter: 0,
        }
    }

    /// The consumer's participant id.
    pub fn consumer_id(&self) -> &ParticipantId {
        &self.consumer.id
    }

    /// The provider's participant id.
    pub fn provider_id(&self) -> &ParticipantId {
        &self.provider.id
    }

    fn party(&self, role: Role) -> &Party {
        match role {
            Role::Consumer => &self.consumer,
            Role::Provider => &self.provider,
        }
    }

    fn party_mut(&mut self, role: Role) -> &mut Party {
        match role {
            Role::Consumer => &mut self.consumer,
            Role::Provider => &mut self.provider,
        }
    }

    /// The next context for `role`: one second later, fresh entropy.
    fn tick(&mut self) -> (Timestamp, [u8; 32]) {
        self.now = self.now.plus_millis(1000);
        self.counter += 1;
        let mut entropy = [0u8; 32];
        for (i, b) in entropy.iter_mut().enumerate() {
            let shift = (i % 8) * 8;
            #[allow(clippy::cast_possible_truncation)]
            let byte = (self.counter >> shift) as u8;
            *b = byte ^ u8::try_from(i).unwrap_or(0);
        }
        (self.now, entropy)
    }

    fn run<T>(&mut self, role: Role, f: impl FnOnce(&Ctx<'_>) -> Result<T, Error>) -> Result<T, Error> {
        let (now, entropy) = self.tick();
        let local = self.party(role).id.clone();
        let ctx = Ctx { now, entropy, local: &local, callbacks: &https_only };
        f(&ctx)
    }

    fn load(&self, role: Role, pid: &str) -> Result<Negotiation, Error> {
        let (_, snapshot) = self.party(role).store.get(pid).ok_or(Error::NotFound)?;
        Ok(Negotiation::from_snapshot(snapshot)?)
    }

    fn load_transfer(&self, role: Role, pid: &str) -> Result<Transfer, Error> {
        let (_, snapshot) = self.party(role).transfers.get(pid).ok_or(Error::NotFound)?;
        Ok(Transfer::from_snapshot(snapshot)?)
    }

    fn find_transfer(
        &self,
        role: Role,
        sender: &ParticipantId,
        peer_pid: &str,
    ) -> Result<Option<Transfer>, Error> {
        for (_, snapshot) in self.party(role).transfers.values() {
            let t = Transfer::from_snapshot(snapshot)?;
            if t.counterparty() == sender && t.peer_pid() == Some(peer_pid) {
                return Ok(Some(t));
            }
        }
        Ok(None)
    }

    /// `role`'s negotiation holding agreement `id`, as a connector's agreement index would
    /// find it.
    fn negotiation_with_agreement(&self, role: Role, id: &str) -> Result<Option<Negotiation>, Error> {
        for (_, snapshot) in self.party(role).store.values() {
            let n = Negotiation::from_snapshot(snapshot)?;
            if n.agreement().is_some_and(|a| a.id.as_str() == id) {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }

    /// `role`'s negotiation with `sender` whose peer pid is `peer_pid`, as a connector's
    /// secondary index would find it.
    fn find(&self, role: Role, sender: &ParticipantId, peer_pid: &str) -> Result<Option<Negotiation>, Error> {
        for (_, snapshot) in self.party(role).store.values() {
            let n = Negotiation::from_snapshot(snapshot)?;
            if n.counterparty() == sender && n.peer_pid() == Some(peer_pid) {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }

    fn store_mut(&mut self, role: Role, protocol: Protocol) -> &mut BTreeMap<String, (u64, String)> {
        let party = self.party_mut(role);
        match protocol {
            Protocol::Transfer => &mut party.transfers,
            _ => &mut party.store,
        }
    }

    /// Stores a step's result with compare-and-swap (or not at all when it changed nothing),
    /// then sends what it says.
    fn commit_parts(
        &mut self,
        role: Role,
        protocol: Protocol,
        write: Option<Write>,
        sends: Sends,
    ) -> Result<(), Error> {
        if let Some(Write { pid, revision, snapshot }) = write {
            let store = self.store_mut(role, protocol);
            let stored = store.get(&pid).map_or(0, |(revision, _)| *revision);
            if revision != stored + 1 {
                return Err(Error::Conflict { stored, attempted: revision });
            }
            store.insert(pid, (revision, snapshot));
        }
        if let Some(reply) = sends.reply {
            self.in_flight.push(Delivery {
                to: role.peer(),
                protocol,
                status: Some(reply.status()),
                url: None,
                body: reply.body().into(),
            });
        }
        if let Some((url, body)) = sends.outbound {
            self.in_flight.push(Delivery { to: role.peer(), protocol, status: None, url: Some(url), body });
        }
        Ok(())
    }

    fn commit(&mut self, role: Role, step: Step) -> Result<(), Error> {
        let write = step
            .changed()
            .then(|| Write::of(step.next().local_pid(), step.next().revision(), step.next().to_snapshot()));
        let write = write.transpose()?;
        let committed = step.persisted();
        self.log.extend(committed.transitions().iter().map(|t| (role, *t)));
        let sends = Sends {
            reply: committed.reply().cloned(),
            outbound: committed.outbound().map(|o| (o.url().into(), o.body().into())),
        };
        self.commit_parts(role, Protocol::Negotiation, write, sends)
    }

    fn commit_transfer(&mut self, role: Role, step: transfer::Step) -> Result<(), Error> {
        let write = step
            .changed()
            .then(|| Write::of(step.next().local_pid(), step.next().revision(), step.next().to_snapshot()));
        let write = write.transpose()?;
        let committed = step.persisted();
        let sends = Sends {
            reply: committed.reply().cloned(),
            outbound: committed.outbound().map(|o| (o.url().into(), o.body().into())),
        };
        self.commit_parts(role, Protocol::Transfer, write, sends)
    }

    /// The consumer requests `offer` from the provider. Returns the consumer's pid.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when the offer has no permission or prohibition.
    pub fn consumer_requests(&mut self, offer: MessageOffer) -> Result<ConsumerPid, Error> {
        let request = negotiation::Request {
            offer,
            provider: self.provider.id.clone(),
            provider_address: self.provider.address.clone(),
            callback: self.consumer.address.clone(),
        };
        let step = self.run(Role::Consumer, |ctx| Ok(negotiation::request(request, ctx)?))?;
        let pid = step.next().consumer_pid().cloned().ok_or(Error::NotFound)?;
        self.commit(Role::Consumer, step)?;
        Ok(pid)
    }

    /// The provider offers `offer` to the consumer. Returns the provider's pid.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when the offer has no permission or prohibition.
    pub fn provider_offers(&mut self, offer: MessageOffer) -> Result<ProviderPid, Error> {
        let o = negotiation::Offer {
            offer,
            consumer: self.consumer.id.clone(),
            consumer_address: self.consumer.address.clone(),
            callback: self.provider.address.clone(),
        };
        let step = self.run(Role::Provider, |ctx| Ok(negotiation::offer(o, ctx)?))?;
        let pid = step.next().provider_pid().cloned().ok_or(Error::NotFound)?;
        self.commit(Role::Provider, step)?;
        Ok(pid)
    }

    /// The consumer requests a transfer under its FINALIZED negotiation `negotiation`: pull
    /// when `data_address` is `None`, push to it otherwise. Returns the transfer's
    /// consumer pid.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], or [`Error::Refused`] when the negotiation is not FINALIZED.
    pub fn consumer_requests_transfer(
        &mut self,
        negotiation: &ConsumerPid,
        format: &str,
        data_address: Option<DataAddress>,
    ) -> Result<ConsumerPid, Error> {
        let n = self.load(Role::Consumer, negotiation.as_str())?;
        let callback = self.consumer.address.clone();
        let step = self.run(Role::Consumer, |ctx| {
            let request =
                transfer::Request { negotiation: &n, format: format.into(), data_address, callback };
            Ok(transfer::request(request, ctx)?)
        })?;
        let pid = step.next().consumer_pid().cloned().ok_or(Error::NotFound)?;
        self.commit_transfer(Role::Consumer, step)?;
        Ok(pid)
    }

    /// The provider acts on its transfer `pid`: `f` gets the stored transfer and a context.
    ///
    /// # Errors
    ///
    /// As [`Pair::provider_acts`].
    pub fn provider_transfer_acts(
        &mut self,
        pid: &ProviderPid,
        f: impl FnOnce(&Transfer, &Ctx<'_>) -> Result<transfer::Step, Refusal>,
    ) -> Result<(), Error> {
        self.transfer_acts(Role::Provider, pid.as_str(), f)
    }

    /// The consumer acts on its transfer `pid`, as [`Pair::provider_transfer_acts`].
    ///
    /// # Errors
    ///
    /// As [`Pair::provider_acts`].
    pub fn consumer_transfer_acts(
        &mut self,
        pid: &ConsumerPid,
        f: impl FnOnce(&Transfer, &Ctx<'_>) -> Result<transfer::Step, Refusal>,
    ) -> Result<(), Error> {
        self.transfer_acts(Role::Consumer, pid.as_str(), f)
    }

    fn transfer_acts(
        &mut self,
        role: Role,
        pid: &str,
        f: impl FnOnce(&Transfer, &Ctx<'_>) -> Result<transfer::Step, Refusal>,
    ) -> Result<(), Error> {
        let t = self.load_transfer(role, pid)?;
        let step = self.run(role, |ctx| Ok(f(&t, ctx)?))?;
        self.commit_transfer(role, step)
    }

    /// The provider acts on its negotiation `pid`: `f` gets the stored negotiation and a
    /// context, and returns the step of a decision or of [`Negotiation::terminate`].
    ///
    /// # Errors
    ///
    /// What `f` returns, [`Error::NotFound`], or [`Error::Conflict`] when the step was
    /// computed from an older revision than the stored one.
    pub fn provider_acts(
        &mut self,
        pid: &ProviderPid,
        f: impl FnOnce(&Negotiation, &Ctx<'_>) -> Result<Step, Refusal>,
    ) -> Result<(), Error> {
        self.acts(Role::Provider, pid.as_str(), f)
    }

    /// The consumer acts on its negotiation `pid`, as [`Pair::provider_acts`].
    ///
    /// # Errors
    ///
    /// As [`Pair::provider_acts`].
    pub fn consumer_acts(
        &mut self,
        pid: &ConsumerPid,
        f: impl FnOnce(&Negotiation, &Ctx<'_>) -> Result<Step, Refusal>,
    ) -> Result<(), Error> {
        self.acts(Role::Consumer, pid.as_str(), f)
    }

    fn acts(
        &mut self,
        role: Role,
        pid: &str,
        f: impl FnOnce(&Negotiation, &Ctx<'_>) -> Result<Step, Refusal>,
    ) -> Result<(), Error> {
        let n = self.load(role, pid)?;
        let step = self.run(role, |ctx| Ok(f(&n, ctx)?))?;
        self.commit(role, step)
    }

    /// The transitions both parties took since the last call, in order.
    pub fn take_transitions(&mut self) -> Vec<(Role, Transition)> {
        core::mem::take(&mut self.log)
    }

    /// Sends `role`'s last message for negotiation or transfer `pid` again, as a sender
    /// does until the peer acknowledges it.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] when there is no such process or it has sent nothing.
    pub fn retransmit(&mut self, role: Role, pid: &str) -> Result<(), Error> {
        let (protocol, url, body) = if self.party(role).transfers.contains_key(pid) {
            let t = self.load_transfer(role, pid)?;
            let out = t.retransmit().ok_or(Error::NotFound)?;
            (Protocol::Transfer, out.url().into(), out.body().into())
        } else {
            let n = self.load(role, pid)?;
            let out = n.retransmit().ok_or(Error::NotFound)?;
            (Protocol::Negotiation, out.url().into(), out.body().into())
        };
        self.in_flight.push(Delivery { to: role.peer(), protocol, status: None, url: Some(url), body });
        Ok(())
    }

    /// What is on its way, oldest first.
    pub fn in_flight(&self) -> &[Delivery] {
        &self.in_flight
    }

    /// Delivers the `i`-th of [`Pair::in_flight`].
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] when there is no such delivery; otherwise whatever the receiving
    /// party refused (the delivery is dropped, as a sender would drop it after an error).
    pub fn deliver(&mut self, i: usize) -> Result<(), Error> {
        if i >= self.in_flight.len() {
            return Err(Error::NotFound);
        }
        let d = self.in_flight.remove(i);
        if d.protocol == Protocol::Transfer {
            return self.deliver_transfer(&d);
        }
        let message = negotiation::Message::decode(d.body.as_bytes(), &Limits::default())?;
        if matches!(message, negotiation::Message::Error(_)) {
            return Ok(());
        }
        let sender = self.party(d.to.peer()).id.clone();
        let current = match message.lookup(d.to) {
            Some(Lookup::Local(pid)) if self.party(d.to).store.contains_key(pid) => {
                Some(self.load(d.to, pid)?)
            }
            Some(Lookup::Peer(peer_pid)) => self.find(d.to, &sender, peer_pid)?,
            _ => None,
        };
        let from = Participant::authenticated(sender);
        let step = self.run(d.to, |ctx| {
            Ok(negotiation::receive(current.as_ref(), Inbound { from: &from, message }, ctx)?)
        })?;
        self.commit(d.to, step)
    }

    fn deliver_transfer(&mut self, d: &Delivery) -> Result<(), Error> {
        let message = transfer::Message::decode(d.body.as_bytes(), &Limits::default())?;
        if matches!(message, transfer::Message::Error(_)) {
            return Ok(());
        }
        let sender = self.party(d.to.peer()).id.clone();
        let current = match message.lookup(d.to) {
            Some(Lookup::Local(pid)) if self.party(d.to).transfers.contains_key(pid) => {
                Some(self.load_transfer(d.to, pid)?)
            }
            Some(Lookup::Peer(peer_pid)) => self.find_transfer(d.to, &sender, peer_pid)?,
            _ => None,
        };
        let negotiation = match message.agreement_id() {
            Some(id) => self.negotiation_with_agreement(d.to, id.as_str())?,
            None => None,
        };
        let from = Participant::authenticated(sender);
        let step = self.run(d.to, |ctx| {
            let inbound = transfer::Inbound { from: &from, message, negotiation: negotiation.as_ref() };
            Ok(transfer::receive(current.as_ref(), inbound, ctx)?)
        })?;
        self.commit_transfer(d.to, step)
    }

    /// Delivers everything in order, including what the deliveries produce.
    ///
    /// # Errors
    ///
    /// The first error of [`Pair::deliver`]; the rest stays in flight.
    pub fn deliver_all(&mut self) -> Result<(), Error> {
        while !self.in_flight.is_empty() {
            self.deliver(0)?;
        }
        Ok(())
    }

    /// Drops the `i`-th of [`Pair::in_flight`], as a network that loses one message or one
    /// reply would.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] when there is no such delivery.
    pub fn lose(&mut self, i: usize) -> Result<Delivery, Error> {
        if i >= self.in_flight.len() {
            return Err(Error::NotFound);
        }
        Ok(self.in_flight.remove(i))
    }

    /// Drops everything in flight, as a network that loses messages would.
    pub fn drop_in_flight(&mut self) {
        self.in_flight.clear();
    }

    /// The consumer's negotiation `pid`, loaded from its snapshot.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], or [`Error::Snapshot`] if it does not load.
    pub fn consumer(&self, pid: &ConsumerPid) -> Result<Negotiation, Error> {
        self.load(Role::Consumer, pid.as_str())
    }

    /// The provider's negotiation `pid`, loaded from its snapshot.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], or [`Error::Snapshot`] if it does not load.
    pub fn provider(&self, pid: &ProviderPid) -> Result<Negotiation, Error> {
        self.load(Role::Provider, pid.as_str())
    }

    /// The consumer's transfer `pid`, loaded from its snapshot.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], or [`Error::Snapshot`] if it does not load.
    pub fn consumer_transfer(&self, pid: &ConsumerPid) -> Result<Transfer, Error> {
        self.load_transfer(Role::Consumer, pid.as_str())
    }

    /// The provider's transfer `pid`, loaded from its snapshot.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`], or [`Error::Snapshot`] if it does not load.
    pub fn provider_transfer(&self, pid: &ProviderPid) -> Result<Transfer, Error> {
        self.load_transfer(Role::Provider, pid.as_str())
    }

    /// The consumer's only transfer's pid, once there is exactly one.
    pub fn consumer_transfer_pid(&self) -> Option<ConsumerPid> {
        match self.consumer.transfers.keys().collect::<Vec<_>>().as_slice() {
            [one] => ConsumerPid::new(one.as_str()).ok(),
            _ => None,
        }
    }

    /// The provider's only transfer's pid, once there is exactly one.
    pub fn provider_transfer_pid(&self) -> Option<ProviderPid> {
        match self.provider.transfers.keys().collect::<Vec<_>>().as_slice() {
            [one] => ProviderPid::new(one.as_str()).ok(),
            _ => None,
        }
    }

    /// The provider's only negotiation's pid, once there is exactly one.
    pub fn provider_pid(&self) -> Option<ProviderPid> {
        match self.provider.store.keys().collect::<Vec<_>>().as_slice() {
            [one] => ProviderPid::new(one.as_str()).ok(),
            _ => None,
        }
    }

    /// The consumer's only negotiation's pid, once there is exactly one.
    pub fn consumer_pid(&self) -> Option<ConsumerPid> {
        match self.consumer.store.keys().collect::<Vec<_>>().as_slice() {
            [one] => ConsumerPid::new(one.as_str()).ok(),
            _ => None,
        }
    }

    /// Replaces the stored snapshot of `role`'s negotiation or transfer `pid`, keeping its
    /// revision: to test what a corrupted store does.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`].
    pub fn tamper(&mut self, role: Role, pid: &str, snapshot: String) -> Result<(), Error> {
        let party = self.party_mut(role);
        let entry = match party.store.get_mut(pid) {
            Some(entry) => entry,
            None => party.transfers.get_mut(pid).ok_or(Error::NotFound)?,
        };
        entry.1 = snapshot;
        Ok(())
    }

    /// A description of the queue, for test failure messages.
    pub fn describe(&self) -> String {
        let mut out = String::new();
        for (i, d) in self.in_flight.iter().enumerate() {
            let _ = writeln!(
                out,
                "{i}: {:?} {} to {} {}",
                d.protocol,
                if d.is_reply() { "reply" } else { "message" },
                d.to,
                d.url.as_deref().unwrap_or("")
            );
        }
        out
    }
}

struct Write {
    pid: String,
    revision: u64,
    snapshot: String,
}

impl Write {
    fn of(pid: Option<&str>, revision: u64, snapshot: String) -> Result<Self, Error> {
        Ok(Self { pid: pid.ok_or(Error::NotFound)?.into(), revision, snapshot })
    }
}

struct Sends {
    reply: Option<Reply>,
    outbound: Option<(String, String)>,
}
