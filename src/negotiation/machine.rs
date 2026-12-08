//! The steps: received messages and local actions, each checked against the table.

use alloc::format;
use alloc::string::String;
use alloc::vec;

use super::message::{
    AgreementVerification, ContractAgreement, ContractOffer, ContractRequest, EventType, Message,
    NegotiationAck, NegotiationEvent, NegotiationTermination,
};
use super::{
    Cause, Ctx, Inbound, MessageKind, Negotiation, Offer, Outbound, Reason, Request, Role, State, Step,
    Termination, Transition, lookup,
};
use crate::callback::CallbackUrl;
use crate::id::{ConsumerPid, ProviderPid};
use crate::participant::Participant;
use crate::policy::{Agreement, MessageOffer};
use crate::refusal::{Code, Refusal, Reply, clause};

pub(super) fn halves(entropy: &[u8; 32]) -> ([u8; 16], [u8; 16]) {
    let first = entropy.first_chunk::<16>().copied().unwrap_or_default();
    let last = entropy.last_chunk::<16>().copied().unwrap_or_default();
    (first, last)
}

/// Applies one inbound message to the stored negotiation that [`Message::lookup`] found, or
/// to none.
///
/// `receive` takes the six negotiation messages and the `ContractNegotiation`
/// acknowledgement of a message this party sent: an acknowledgement only fills in the
/// peer's process id when it is still missing.
///
/// A copy of the last message received — same kind, same `@id` (or none), same content,
/// nothing sent since — is answered again as the original was (201 for a message that
/// started the negotiation, 200 otherwise), with the current state and a step that
/// [changed](Step::changed) nothing. Two messages with different `@id`s are two messages.
///
/// # Errors
///
/// A [`Refusal`]: `process.unknown` when there is no such negotiation,
/// `process.not-owner` when it is bound to another participant (both 404 to the peer),
/// `process.direction`, `process.terminal`, `process.transition`,
/// `negotiation.offer-mismatch` (a starting message reusing a process id with other terms),
/// `negotiation.agreement-mismatch`, `callback.refused`.
pub fn receive(current: Option<&Negotiation>, inbound: Inbound<'_>, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    let Inbound { from, message } = inbound;
    let provider_pid = message.provider_pid().cloned();
    let consumer_pid = message.consumer_pid().cloned();
    let result = match current {
        None => start(from, message, ctx),
        Some(n) if starts(&message) => restart(n, from, &message),
        Some(n) => proceed(n, from, message, ctx),
    };
    result.map_err(|r| {
        r.echoing(
            provider_pid.as_ref().map(ProviderPid::as_str),
            consumer_pid.as_ref().map(ConsumerPid::as_str),
        )
    })
}

/// A consumer starts a negotiation: REQUESTED, with a `ContractRequestMessage` to send.
///
/// # Errors
///
/// `decode.field` when the offer has neither a permission nor a prohibition.
pub fn request(r: Request, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    check_offer(&r.offer, clause::REQUEST)?;
    let (pid, _) = halves(&ctx.entropy);
    let consumer_pid = ConsumerPid::minted(pid);
    let message = Message::Request(ContractRequest {
        id: None,
        provider_pid: None,
        consumer_pid: consumer_pid.clone(),
        offer: r.offer.clone(),
        callback_address: Some(r.callback),
    });
    let url = r.provider_address.join(&["negotiations", "request"]);
    let n = Negotiation {
        role: Role::Consumer,
        state: State::Requested,
        provider_pid: None,
        consumer_pid: Some(consumer_pid),
        counterparty: r.provider,
        peer_address: r.provider_address,
        offer: r.offer,
        offered_by: Role::Consumer,
        agreement: None,
        termination: None,
        last_sent: None,
        last_received: None,
        last_received_id: None,
        revision: 0,
        entered_at: ctx.now,
    };
    created(n, MessageKind::Request, &message, url)
}

/// A provider starts a negotiation: OFFERED, with a `ContractOfferMessage` to send.
///
/// # Errors
///
/// `decode.field` when the offer has neither a permission nor a prohibition.
pub fn offer(o: Offer, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    check_offer(&o.offer, clause::OFFER)?;
    let (pid, _) = halves(&ctx.entropy);
    let provider_pid = ProviderPid::minted(pid);
    let message = Message::Offer(ContractOffer {
        id: None,
        provider_pid: provider_pid.clone(),
        consumer_pid: None,
        offer: o.offer.clone(),
        callback_address: Some(o.callback),
    });
    let url = o.consumer_address.join(&["negotiations", "offers"]);
    let n = Negotiation {
        role: Role::Provider,
        state: State::Offered,
        provider_pid: Some(provider_pid),
        consumer_pid: None,
        counterparty: o.consumer,
        peer_address: o.consumer_address,
        offer: o.offer,
        offered_by: Role::Provider,
        agreement: None,
        termination: None,
        last_sent: None,
        last_received: None,
        last_received_id: None,
        revision: 0,
        entered_at: ctx.now,
    };
    created(n, MessageKind::Offer, &message, url)
}

fn check_offer(offer: &MessageOffer, spec: crate::refusal::SpecRef) -> Result<(), Refusal> {
    if offer.permission.is_empty() && offer.prohibition.is_empty() {
        return Err(Refusal::new(Code::Field, "an offer needs at least one permission or prohibition")
            .at("/offer")
            .citing(spec));
    }
    Ok(())
}

fn created(
    mut n: Negotiation,
    kind: MessageKind,
    message: &Message,
    url: alloc::string::String,
) -> Result<Step, Refusal> {
    let to = lookup(n.role, None, Cause::Sent(kind)).ok_or_else(|| {
        Refusal::new(Code::Transition, "no row starts a negotiation this way")
            .citing(clause::TRANSITION_ERRORS)
    })?;
    let out = Outbound { url, body: message.encode(), audience: n.counterparty.clone(), kind };
    n.state = to;
    n.revision = 1;
    n.last_sent = Some(out.clone());
    Ok(Step {
        next: n,
        transitions: vec![Transition { from: None, to, cause: Cause::Sent(kind) }],
        reply: None,
        outbound: Some(out),
        changed: true,
    })
}

/// A message without a negotiation: only the two that start one are accepted.
fn start(from: &Participant, message: Message, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    let (pid, _) = halves(&ctx.entropy);
    let (role, n, kind) = match message {
        Message::Request(ContractRequest {
            id,
            provider_pid: None,
            consumer_pid,
            offer,
            callback_address,
        }) => {
            let callback = admit(callback_address, ctx, clause::REQUEST_INIT)?;
            let n = Negotiation {
                role: Role::Provider,
                state: State::Requested,
                provider_pid: Some(ProviderPid::minted(pid)),
                consumer_pid: Some(consumer_pid),
                counterparty: from.id().clone(),
                peer_address: callback,
                offer,
                offered_by: Role::Consumer,
                agreement: None,
                termination: None,
                last_sent: None,
                last_received: Some(MessageKind::Request),
                last_received_id: id,
                revision: 1,
                entered_at: ctx.now,
            };
            (Role::Provider, n, MessageKind::Request)
        }
        Message::Offer(ContractOffer { id, provider_pid, consumer_pid: None, offer, callback_address }) => {
            let callback = admit(callback_address, ctx, clause::OFFER_INIT)?;
            let n = Negotiation {
                role: Role::Consumer,
                state: State::Offered,
                provider_pid: Some(provider_pid),
                consumer_pid: Some(ConsumerPid::minted(pid)),
                counterparty: from.id().clone(),
                peer_address: callback,
                offer,
                offered_by: Role::Provider,
                agreement: None,
                termination: None,
                last_sent: None,
                last_received: Some(MessageKind::Offer),
                last_received_id: id,
                revision: 1,
                entered_at: ctx.now,
            };
            (Role::Consumer, n, MessageKind::Offer)
        }
        other => {
            return Err(Refusal::new(
                Code::Unknown,
                format!(
                    "no stored negotiation for this {}; only a request without `providerPid` or \
                     an offer without `consumerPid` starts one",
                    other.type_term()
                ),
            ));
        }
    };
    let to = lookup(role, None, Cause::Received(kind)).unwrap_or(n.state);
    let reply = ack(&n, 201)?;
    Ok(Step {
        next: n,
        transitions: vec![Transition { from: None, to, cause: Cause::Received(kind) }],
        reply: Some(reply),
        outbound: None,
        changed: true,
    })
}

fn admit(
    callback: Option<CallbackUrl>,
    ctx: &Ctx<'_>,
    spec: crate::refusal::SpecRef,
) -> Result<CallbackUrl, Refusal> {
    let Some(callback) = callback else {
        return Err(Refusal::new(
            Code::Field,
            "`callbackAddress` is missing; a message that starts a negotiation needs one",
        )
        .at("/callbackAddress")
        .citing(spec));
    };
    if (ctx.callbacks)(&callback) {
        Ok(callback)
    } else {
        Err(Refusal::new(Code::CallbackRefused, format!("the callback policy refused `{callback}`"))
            .at("/callbackAddress")
            .citing(spec))
    }
}

/// Whether the message starts a negotiation: it carries only the sender's process id.
const fn starts(message: &Message) -> bool {
    matches!(
        message,
        Message::Request(ContractRequest { provider_pid: None, .. })
            | Message::Offer(ContractOffer { consumer_pid: None, .. })
    )
}

/// A starting message given with the negotiation stored for its sender and process id: a
/// retransmission, or a process id reused.
fn restart(n: &Negotiation, from: &Participant, message: &Message) -> Result<Step, Refusal> {
    if from.id() != &n.counterparty {
        return Err(not_owner(n, from));
    }
    let (kind, peer, offer, spec) = match (n.role, message) {
        (Role::Provider, Message::Request(r)) => {
            (MessageKind::Request, r.consumer_pid.as_str(), &r.offer, clause::REQUEST_INIT)
        }
        (Role::Consumer, Message::Offer(o)) => {
            (MessageKind::Offer, o.provider_pid.as_str(), &o.offer, clause::OFFER_INIT)
        }
        _ => {
            return Err(Refusal::new(
                Code::Unknown,
                "the message cannot have started the stored negotiation",
            ));
        }
    };
    if n.peer_pid() != Some(peer) {
        return Err(Refusal::new(
            Code::Unknown,
            "the message's process ids do not match the stored negotiation",
        ));
    }
    if n.last_received != Some(kind) {
        return Err(Refusal::new(
            Code::Transition,
            format!(
                "`{peer}` started a negotiation that has moved on to {}; a new one needs a new process id",
                n.state
            ),
        ));
    }
    if offer != &n.offer {
        return Err(Refusal::new(
            Code::PidReused,
            format!(
                "`{peer}` already names a negotiation with other terms; a new one needs a new process id"
            ),
        )
        .at("/offer")
        .citing(spec));
    }
    if message.id() != n.last_received_id.as_deref() {
        return Err(Refusal::new(
            Code::PidReused,
            format!("`{peer}` already names a negotiation another message started; a new one needs a new process id"),
        )
        .at("/@id")
        .citing(spec));
    }
    unchanged(n, 201)
}

/// The answer to a copy: the stored negotiation, acknowledged again.
fn unchanged(n: &Negotiation, status: u16) -> Result<Step, Refusal> {
    Ok(Step {
        next: n.clone(),
        transitions: vec![],
        reply: Some(ack(n, status)?),
        outbound: None,
        changed: false,
    })
}

/// Whether `message`, of the kind last received, repeats it: its content equals what was
/// stored from it.
fn repeats(n: &Negotiation, message: &Message) -> bool {
    match message {
        Message::Request(r) => n.offered_by == Role::Consumer && r.offer == n.offer,
        Message::Offer(o) => n.offered_by == Role::Provider && o.offer == n.offer,
        Message::Agreement(a) => n.agreement.as_ref() == Some(&a.agreement),
        Message::Termination(t) => n
            .termination
            .as_ref()
            .is_some_and(|x| x.by == n.role.peer() && x.code == t.code && x.reason == t.reason),
        _ => true,
    }
}

fn not_owner(n: &Negotiation, from: &Participant) -> Refusal {
    Refusal::new(
        Code::NotOwner,
        format!("the negotiation is bound to `{}`, the message comes from `{}`", n.counterparty, from.id()),
    )
}

/// A consumer's check of a received agreement against the negotiation `[DSP §7.2.5]`.
fn check_agreement(n: &Negotiation, agreement: &Agreement, ctx: &Ctx<'_>) -> Result<(), Refusal> {
    if let Some(d) = n.offer.terms().diff(&agreement.terms()) {
        return Err(Refusal::new(
            Code::AgreementMismatch,
            format!(
                "the agreement does not grant the offer under negotiation: {}",
                d.between("the offer", "the agreement")
            ),
        )
        .at(format!("/agreement/{}", d.part().as_str())));
    }
    if agreement.assigner != n.counterparty {
        return Err(Refusal::new(
            Code::AgreementMismatch,
            format!("the assigner is `{}`, the provider is `{}`", agreement.assigner, n.counterparty),
        )
        .at("/agreement/assigner"));
    }
    if &agreement.assignee != ctx.local {
        return Err(Refusal::new(
            Code::AgreementMismatch,
            format!("the assignee is `{}`, this consumer is `{}`", agreement.assignee, ctx.local),
        )
        .at("/agreement/assignee"));
    }
    Ok(())
}

/// A message for a stored negotiation.
fn proceed(n: &Negotiation, from: &Participant, message: Message, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    if from.id() != &n.counterparty {
        return Err(not_owner(n, from));
    }
    let mut next = n.clone();
    bind_pids(&mut next, &message)?;

    let Some(kind) = message.kind() else {
        return match message {
            Message::Ack(_) if &next == n => {
                Ok(Step { next, transitions: vec![], reply: None, outbound: None, changed: false })
            }
            Message::Ack(_) => {
                next.revision += 1;
                Ok(Step { next, transitions: vec![], reply: None, outbound: None, changed: true })
            }
            _ => Err(Refusal::new(
                Code::Direction,
                "an error response changes no state; it is not a message to receive",
            )
            .citing(clause::ERROR)),
        };
    };
    if n.last_received == Some(kind) && n.last_received_id.as_deref() == message.id() && repeats(n, &message)
    {
        return unchanged(n, 200);
    }
    if kind.sender() == Some(n.role) {
        return Err(Refusal::new(Code::Direction, format!("a {} never receives a {kind} message", n.role))
            .citing(spec_of(kind)));
    }
    if n.state.is_terminal() {
        return Err(Refusal::new(Code::Terminal, format!("the negotiation is {}; nothing follows", n.state)));
    }
    let received = transit(&mut next, Cause::Received(kind), ctx)?;
    next.last_received_id = message.id().map(String::from);
    match message {
        Message::Request(r) => {
            next.offer = r.offer;
            next.offered_by = Role::Consumer;
        }
        Message::Offer(o) => {
            next.offer = o.offer;
            next.offered_by = Role::Provider;
        }
        Message::Agreement(a) => {
            check_agreement(n, &a.agreement, ctx)?;
            next.agreement = Some(a.agreement);
        }
        Message::Termination(t) => {
            next.termination = Some(Termination { by: n.role.peer(), code: t.code, reason: t.reason });
        }
        _ => {}
    }
    next.last_received = Some(kind);
    let reply = ack(&next, 200)?;
    next.revision += 1;
    Ok(Step { next, transitions: vec![received], reply: Some(reply), outbound: None, changed: true })
}

/// The message's pids must name this negotiation: this party's own exactly, the peer's
/// when known. A missing peer pid is filled in, never replaced.
fn bind_pids(next: &mut Negotiation, message: &Message) -> Result<(), Refusal> {
    let unknown =
        || Refusal::new(Code::Unknown, "the message's process ids do not match the stored negotiation");
    let (own_matches, peer) = match next.role {
        Role::Provider => (
            message.provider_pid().is_some() && message.provider_pid() == next.provider_pid.as_ref(),
            message.consumer_pid().map(ConsumerPid::as_str),
        ),
        Role::Consumer => (
            message.consumer_pid().is_some() && message.consumer_pid() == next.consumer_pid.as_ref(),
            message.provider_pid().map(ProviderPid::as_str),
        ),
    };
    if !own_matches {
        return Err(unknown());
    }
    let Some(peer) = peer else {
        return Ok(());
    };
    match next.role {
        Role::Provider => match &next.consumer_pid {
            Some(known) if known.as_str() != peer => return Err(unknown()),
            Some(_) => {}
            None => next.consumer_pid = Some(ConsumerPid::new(peer).map_err(|_| unknown())?),
        },
        Role::Consumer => match &next.provider_pid {
            Some(known) if known.as_str() != peer => return Err(unknown()),
            Some(_) => {}
            None => next.provider_pid = Some(ProviderPid::new(peer).map_err(|_| unknown())?),
        },
    }
    Ok(())
}

const fn spec_of(kind: MessageKind) -> crate::refusal::SpecRef {
    match kind {
        MessageKind::Request => clause::REQUEST,
        MessageKind::Offer => clause::OFFER,
        MessageKind::Agreement => clause::AGREEMENT,
        MessageKind::Verification => clause::VERIFICATION,
        MessageKind::Accepted | MessageKind::Finalized => clause::EVENT,
        MessageKind::Termination => clause::TERMINATION,
    }
}

/// Moves `next` along the table, or refuses.
fn transit(next: &mut Negotiation, cause: Cause, ctx: &Ctx<'_>) -> Result<Transition, Refusal> {
    if next.state.is_terminal() {
        return Err(Refusal::new(
            Code::Terminal,
            format!("the negotiation is {}; nothing follows", next.state),
        ));
    }
    let (verb, kind) = match cause {
        Cause::Received(k) => ("receive", k),
        Cause::Sent(k) => ("send", k),
    };
    let to = lookup(next.role, Some(next.state), cause).ok_or_else(|| {
        Refusal::new(
            Code::Transition,
            format!("a {} in {} cannot {verb} a {kind} message", next.role, next.state),
        )
    })?;
    let t = Transition { from: Some(next.state), to, cause };
    next.state = to;
    next.entered_at = ctx.now;
    Ok(t)
}

/// A local action: `edit` the negotiation, move it along the table on `kind` sent, and
/// build the message.
pub(super) fn act(
    n: &Negotiation,
    kind: MessageKind,
    ctx: &Ctx<'_>,
    edit: impl FnOnce(&mut Negotiation),
) -> Result<Step, Refusal> {
    let mut next = n.clone();
    edit(&mut next);
    let t = transit(&mut next, Cause::Sent(kind), ctx)?;
    let out = build_outbound(&next, kind)?;
    next.last_sent = Some(out.clone());
    next.last_received = None;
    next.last_received_id = None;
    next.revision += 1;
    Ok(Step { next, transitions: vec![t], reply: None, outbound: Some(out), changed: true })
}

impl Negotiation {
    /// Ends the negotiation from any non-terminal state `[DSP §7.2.6]`.
    ///
    /// While the peer's process id is unknown — a request or a first offer never answered —
    /// there is nobody to address: the negotiation ends here, with no message to send and
    /// nothing left to [retransmit](Negotiation::retransmit).
    ///
    /// # Errors
    ///
    /// `process.terminal` when it has already ended.
    pub fn terminate(&self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        let record = |n: &mut Negotiation| {
            n.termination = Some(Termination { by: n.role, code: reason.code, reason: reason.reason });
        };
        if self.peer_pid().is_some() {
            return act(self, MessageKind::Termination, ctx, record);
        }
        let mut next = self.clone();
        record(&mut next);
        let t = transit(&mut next, Cause::Sent(MessageKind::Termination), ctx)?;
        next.last_sent = None;
        next.last_received = None;
        next.last_received_id = None;
        next.revision += 1;
        Ok(Step { next, transitions: vec![t], reply: None, outbound: None, changed: true })
    }
}

/// The answer to `GET /negotiations/:pid` `[DSP §8.2.1]`, given the negotiation stored
/// under `pid` or none: 200 with the state for the counterparty.
///
/// # Errors
///
/// `process.unknown` when there is none and `process.not-owner` when it is bound to another
/// participant: the same 404 to the peer. `process.transition` while the peer's process id is
/// unknown.
pub fn query(current: Option<&Negotiation>, from: &Participant) -> Result<Reply, Refusal> {
    let Some(n) = current else {
        return Err(Refusal::new(Code::Unknown, "no stored negotiation under that id").citing(clause::QUERY));
    };
    if from.id() != &n.counterparty {
        return Err(not_owner(n, from).citing(clause::QUERY));
    }
    ack(n, 200)
}

fn pids(n: &Negotiation) -> Result<(ProviderPid, ConsumerPid), Refusal> {
    match (&n.provider_pid, &n.consumer_pid) {
        (Some(p), Some(c)) => Ok((p.clone(), c.clone())),
        _ => Err(Refusal::new(
            Code::Transition,
            "the peer's process id is not known yet; wait for its reply or callback",
        )),
    }
}

fn ack(n: &Negotiation, status: u16) -> Result<Reply, Refusal> {
    let (provider_pid, consumer_pid) = pids(n)?;
    let body = Message::Ack(NegotiationAck { provider_pid, consumer_pid, state: n.state }).encode();
    Ok(Reply::new(status, body))
}

fn build_outbound(n: &Negotiation, kind: MessageKind) -> Result<Outbound, Refusal> {
    let (provider_pid, consumer_pid) = pids(n)?;
    let (ppid, cpid) = (provider_pid.clone(), consumer_pid.clone());
    let (message, path): (Message, alloc::vec::Vec<&str>) = match kind {
        MessageKind::Request => (
            Message::Request(ContractRequest {
                id: None,
                provider_pid: Some(provider_pid),
                consumer_pid,
                offer: n.offer.clone(),
                callback_address: None,
            }),
            vec!["negotiations", ppid.as_str(), "request"],
        ),
        MessageKind::Offer => (
            Message::Offer(ContractOffer {
                id: None,
                provider_pid,
                consumer_pid: Some(consumer_pid),
                offer: n.offer.clone(),
                callback_address: None,
            }),
            vec!["negotiations", cpid.as_str(), "offers"],
        ),
        MessageKind::Agreement => {
            let agreement = n
                .agreement
                .clone()
                .ok_or_else(|| Refusal::new(Code::Transition, "there is no agreement to send"))?;
            (
                Message::Agreement(ContractAgreement { id: None, provider_pid, consumer_pid, agreement }),
                vec!["negotiations", cpid.as_str(), "agreement"],
            )
        }
        MessageKind::Verification => (
            Message::Verification(AgreementVerification { id: None, provider_pid, consumer_pid }),
            vec!["negotiations", ppid.as_str(), "agreement", "verification"],
        ),
        MessageKind::Accepted | MessageKind::Finalized => {
            let (event, path): (EventType, alloc::vec::Vec<&str>) = if kind == MessageKind::Accepted {
                (EventType::Accepted, vec!["negotiations", ppid.as_str(), "events"])
            } else {
                (EventType::Finalized, vec!["negotiations", cpid.as_str(), "events"])
            };
            (Message::Event(NegotiationEvent { id: None, provider_pid, consumer_pid, event }), path)
        }
        MessageKind::Termination => {
            let (code, reason) =
                n.termination.as_ref().map(|t| (t.code.clone(), t.reason.clone())).unwrap_or_default();
            let path: alloc::vec::Vec<&str> = match n.role {
                Role::Provider => vec!["negotiations", cpid.as_str(), "termination"],
                Role::Consumer => vec!["negotiations", ppid.as_str(), "termination"],
            };
            (
                Message::Termination(NegotiationTermination {
                    id: None,
                    provider_pid,
                    consumer_pid,
                    code,
                    reason,
                }),
                path,
            )
        }
    };
    Ok(Outbound {
        url: n.peer_address.join(&path),
        body: message.encode(),
        audience: n.counterparty.clone(),
        kind,
    })
}
