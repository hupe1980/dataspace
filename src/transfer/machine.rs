//! The steps: received messages and local actions, each checked against the table.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::message::{
    DataAddress, Message, TransferAck, TransferCompletion, TransferNotice, TransferRequest, TransferStart,
};
use super::{
    Cause, Ctx, Inbound, MessageKind, Notice, Outbound, Reason, Request, Role, State, Step, Transfer,
    Transition, lookup,
};
use crate::callback::CallbackUrl;
use crate::id::{AgreementId, ConsumerPid, ProviderPid};
use crate::negotiation::{self, Negotiation};
use crate::participant::Participant;
use crate::policy::Agreement;
use crate::refusal::{Code, Protocol, Refusal, Reply, clause};

fn refuse(code: Code, detail: impl Into<String>) -> Refusal {
    Refusal::new(code, detail).within(Protocol::Transfer)
}

fn minted(ctx: &Ctx<'_>) -> [u8; 16] {
    ctx.entropy.first_chunk::<16>().copied().unwrap_or_default()
}

/// Applies one inbound message to the stored transfer that [`Message::lookup`] found, or to
/// none.
///
/// A request without a stored transfer starts one, but only together with
/// [`Inbound::negotiation`]: a negotiation this party holds as provider, FINALIZED, with the
/// sender, whose agreement the request names. The transfer's dataset is that agreement's.
///
/// A request with the transfer stored for its sender and `consumerPid` is a retransmission
/// `[DSP §9.2.1]`: with the same agreement, format and address it is answered 201 with the
/// current state, and once started the step sends the start message again; with other
/// content it is refused as `process.pid-reused`.
///
/// A copy of the last message received — same kind, same `@id` (or none), same content,
/// nothing sent since — is answered 200 with the current state and a step that
/// [changed](Step::changed) nothing. Two messages with different `@id`s are two messages.
///
/// # Errors
///
/// A [`Refusal`]: `transfer.agreement` (one answer for every request without a usable
/// agreement), `process.unknown`, `process.not-owner` (both 404 to the peer),
/// `process.direction`, `process.terminal`, `process.transition`, `process.pid-reused`,
/// `decode.field` (a pull transfer's first start without an address), `callback.refused`.
pub fn receive(current: Option<&Transfer>, inbound: Inbound<'_>, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    let Inbound { from, message, negotiation } = inbound;
    let provider_pid = message.provider_pid().cloned();
    let consumer_pid = message.consumer_pid().cloned();
    let result = match (current, message) {
        (None, Message::Request(r)) => start(from, r, negotiation, ctx),
        (None, other) => Err(refuse(
            Code::Unknown,
            format!("no stored transfer for this {}; only a request starts one", other.type_term()),
        )),
        (Some(t), Message::Request(r)) => restart(t, from, &r),
        (Some(t), message) => proceed(t, from, message, ctx),
    };
    result.map_err(|r| {
        r.within(Protocol::Transfer).echoing(
            provider_pid.as_ref().map(ProviderPid::as_str),
            consumer_pid.as_ref().map(ConsumerPid::as_str),
        )
    })
}

/// A consumer starts a transfer under its FINALIZED negotiation: REQUESTED, with a
/// `TransferRequestMessage` to send to the provider the negotiation was with.
///
/// # Errors
///
/// `transfer.agreement` when the negotiation is not this consumer's FINALIZED one,
/// `decode.field` when the format is empty.
pub fn request(r: Request<'_>, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    let n = r.negotiation;
    let agreement = match (n.role(), n.state(), n.agreement()) {
        (Role::Consumer, negotiation::State::Finalized, Some(a)) => a,
        (role, state, _) => {
            return Err(refuse(
                Code::TransferAgreement,
                format!(
                    "a transfer needs a consumer's FINALIZED negotiation; this one is a {role}'s in {state}"
                ),
            )
            .citing(clause::TRANSFER_REQUEST));
        }
    };
    if r.format.is_empty() {
        return Err(refuse(Code::Field, "`format` must not be empty")
            .at("/format")
            .citing(clause::TRANSFER_REQUEST));
    }
    let consumer_pid = ConsumerPid::minted(minted(ctx));
    let message = Message::Request(TransferRequest {
        id: None,
        consumer_pid: consumer_pid.clone(),
        agreement_id: agreement.id.clone(),
        format: r.format.clone(),
        data_address: r.data_address.clone(),
        callback_address: r.callback,
    });
    let kind = MessageKind::Request;
    let to = lookup(Role::Consumer, None, Cause::Sent(kind))
        .ok_or_else(|| refuse(Code::Transition, "no row starts a transfer this way"))?;
    let out = Outbound {
        url: n.peer_address().join(&["transfers", "request"]),
        body: message.encode(),
        audience: n.counterparty().clone(),
        kind,
    };
    let t = Transfer {
        role: Role::Consumer,
        state: to,
        provider_pid: None,
        consumer_pid: Some(consumer_pid),
        counterparty: n.counterparty().clone(),
        peer_address: n.peer_address().clone(),
        agreement_id: agreement.id.clone(),
        target: agreement.target.clone(),
        format: r.format,
        push: r.data_address.is_some(),
        data_address: r.data_address,
        suspension: None,
        termination: None,
        last_sent: Some(out.clone()),
        last_received: None,
        last_received_id: None,
        revision: 1,
        entered_at: ctx.now,
    };
    Ok(Step {
        next: t,
        transitions: vec![Transition { from: None, to, cause: Cause::Sent(kind) }],
        reply: None,
        outbound: Some(out),
        changed: true,
    })
}

/// The agreement a request may start a transfer under. Every failure reads the same to the
/// peer; the detail is for the operator.
fn agreement_of<'a>(
    negotiation: Option<&'a Negotiation>,
    from: &Participant,
    id: &AgreementId,
) -> Result<&'a Agreement, Refusal> {
    let refused = |why: String| {
        refuse(Code::TransferAgreement, format!("agreement `{}`: {why}", id.as_str()))
            .at("/agreementId")
            .citing(clause::TRANSFER_REQUEST)
    };
    let Some(n) = negotiation else {
        return Err(refused("no negotiation was given for it".into()));
    };
    if n.role() != Role::Provider {
        return Err(refused("the negotiation given is held as consumer".into()));
    }
    if n.counterparty() != from.id() {
        return Err(refused(format!(
            "the negotiation is with `{}`, the request comes from `{}`",
            n.counterparty(),
            from.id()
        )));
    }
    if n.state() != negotiation::State::Finalized {
        return Err(refused(format!("the negotiation is {}, not FINALIZED", n.state())));
    }
    match n.agreement() {
        Some(a) if &a.id == id => Ok(a),
        _ => Err(refused("the negotiation given holds another agreement".into())),
    }
}

fn admit(callback: CallbackUrl, ctx: &Ctx<'_>) -> Result<CallbackUrl, Refusal> {
    if (ctx.callbacks)(&callback) {
        Ok(callback)
    } else {
        Err(refuse(Code::CallbackRefused, format!("the callback policy refused `{callback}`"))
            .at("/callbackAddress")
            .citing(clause::TRANSFER_REQUEST_INIT))
    }
}

/// A request without a stored transfer: a new one, if its agreement allows it.
fn start(
    from: &Participant,
    r: TransferRequest,
    negotiation: Option<&Negotiation>,
    ctx: &Ctx<'_>,
) -> Result<Step, Refusal> {
    let agreement = agreement_of(negotiation, from, &r.agreement_id)?;
    let peer_address = admit(r.callback_address, ctx)?;
    let kind = MessageKind::Request;
    let to = lookup(Role::Provider, None, Cause::Received(kind))
        .ok_or_else(|| refuse(Code::Transition, "no row starts a transfer this way"))?;
    let t = Transfer {
        role: Role::Provider,
        state: to,
        provider_pid: Some(ProviderPid::minted(minted(ctx))),
        consumer_pid: Some(r.consumer_pid),
        counterparty: from.id().clone(),
        peer_address,
        agreement_id: r.agreement_id,
        target: agreement.target.clone(),
        format: r.format,
        push: r.data_address.is_some(),
        data_address: r.data_address,
        suspension: None,
        termination: None,
        last_sent: None,
        last_received: Some(kind),
        last_received_id: r.id,
        revision: 1,
        entered_at: ctx.now,
    };
    let reply = ack(&t, 201)?;
    Ok(Step {
        next: t,
        transitions: vec![Transition { from: None, to, cause: Cause::Received(kind) }],
        reply: Some(reply),
        outbound: None,
        changed: true,
    })
}

/// A request given with the transfer stored for its sender and `consumerPid`: a
/// retransmission, or a process id reused `[DSP §9.2.1]`.
fn restart(t: &Transfer, from: &Participant, r: &TransferRequest) -> Result<Step, Refusal> {
    if t.role != Role::Provider {
        return Err(
            refuse(Code::Direction, "a consumer never receives a request").citing(clause::TRANSFER_REQUEST)
        );
    }
    if from.id() != &t.counterparty {
        return Err(not_owner(t, from));
    }
    if t.peer_pid() != Some(r.consumer_pid.as_str()) {
        return Err(refuse(Code::Unknown, "the message's process ids do not match the stored transfer"));
    }
    let address = if t.push { t.data_address.as_ref() } else { None };
    if r.agreement_id != t.agreement_id || r.format != t.format || r.data_address.as_ref() != address {
        return Err(refuse(
            Code::PidReused,
            format!(
                "`{}` already names a transfer with another agreement, format or address; a new one needs \
                 a new process id",
                r.consumer_pid.as_str()
            ),
        )
        .citing(clause::TRANSFER_REQUEST));
    }
    // A provider that has started answers a repeated request with its start again.
    let outbound = t.last_sent.clone().filter(|o| o.kind == MessageKind::Start);
    Ok(Step { next: t.clone(), transitions: vec![], reply: Some(ack(t, 201)?), outbound, changed: false })
}

/// Whether `message`, of the kind last received, repeats it.
fn repeats(t: &Transfer, message: &Message) -> bool {
    let same = |stored: Option<&Notice>, n: &TransferNotice| {
        stored.is_some_and(|x| x.by == t.role.peer() && x.code == n.code && x.reason == n.reason)
    };
    match message {
        // An address the step would ignore cannot make a start differ.
        Message::Start(s) => {
            t.push || t.role == Role::Provider || s.data_address.is_none() || s.data_address == t.data_address
        }
        Message::Suspension(n) => same(t.suspension.as_ref(), n),
        Message::Termination(n) => same(t.termination.as_ref(), n),
        Message::Completion(_) => true,
        _ => false,
    }
}

fn not_owner(t: &Transfer, from: &Participant) -> Refusal {
    refuse(
        Code::NotOwner,
        format!("the transfer is bound to `{}`, the message comes from `{}`", t.counterparty, from.id()),
    )
}

/// A message for a stored transfer.
fn proceed(t: &Transfer, from: &Participant, message: Message, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    if from.id() != &t.counterparty {
        return Err(not_owner(t, from));
    }
    let mut next = t.clone();
    bind_pids(&mut next, &message)?;

    let Some(kind) = message.kind() else {
        return match message {
            Message::Ack(_) if &next == t => {
                Ok(Step { next, transitions: vec![], reply: None, outbound: None, changed: false })
            }
            Message::Ack(_) => {
                next.revision += 1;
                Ok(Step { next, transitions: vec![], reply: None, outbound: None, changed: true })
            }
            _ => Err(refuse(
                Code::Direction,
                "an error response changes no state; it is not a message to receive",
            )
            .citing(clause::TRANSFER_ERROR)),
        };
    };
    if t.last_received == Some(kind) && t.last_received_id.as_deref() == message.id() && repeats(t, &message)
    {
        return unchanged(t, 200);
    }
    if t.state.is_terminal() {
        return Err(refuse(Code::Terminal, format!("the transfer is {}; nothing follows", t.state)));
    }
    let received = transit(&mut next, Cause::Received(kind), ctx)?;
    next.last_received_id = message.id().map(String::from);
    match message {
        Message::Start(s) if t.role == Role::Consumer && !t.push => match s.data_address {
            Some(a) => next.data_address = Some(a),
            None if t.state == State::Requested => {
                return Err(refuse(Code::Field, "a pull transfer's first start needs a `dataAddress`")
                    .at("/dataAddress")
                    .citing(clause::TRANSFER_START));
            }
            None => {}
        },
        Message::Suspension(n) => {
            next.suspension = Some(Notice { by: t.role.peer(), code: n.code, reason: n.reason });
        }
        Message::Termination(n) => {
            next.termination = Some(Notice { by: t.role.peer(), code: n.code, reason: n.reason });
        }
        _ => {}
    }
    next.last_received = Some(kind);
    next.revision += 1;
    let reply = ack(&next, 200)?;
    Ok(Step { next, transitions: vec![received], reply: Some(reply), outbound: None, changed: true })
}

/// The answer to a copy: the stored transfer, acknowledged again.
fn unchanged(t: &Transfer, status: u16) -> Result<Step, Refusal> {
    Ok(Step {
        next: t.clone(),
        transitions: vec![],
        reply: Some(ack(t, status)?),
        outbound: None,
        changed: false,
    })
}

/// The message's pids must name this transfer: this party's own exactly, the peer's when
/// known. A missing peer pid is filled in, never replaced.
fn bind_pids(next: &mut Transfer, message: &Message) -> Result<(), Refusal> {
    let unknown = || refuse(Code::Unknown, "the message's process ids do not match the stored transfer");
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

/// Moves `next` along the table, or refuses. Leaving SUSPENDED forgets the suspension.
fn transit(next: &mut Transfer, cause: Cause, ctx: &Ctx<'_>) -> Result<Transition, Refusal> {
    if next.state.is_terminal() {
        return Err(refuse(Code::Terminal, format!("the transfer is {}; nothing follows", next.state)));
    }
    let (verb, kind) = match cause {
        Cause::Received(k) => ("receive", k),
        Cause::Sent(k) => ("send", k),
    };
    let to = lookup(next.role, Some(next.state), cause).ok_or_else(|| {
        refuse(Code::Transition, format!("a {} in {} cannot {verb} a {kind} message", next.role, next.state))
    })?;
    let t = Transition { from: Some(next.state), to, cause };
    next.state = to;
    next.entered_at = ctx.now;
    if to != State::Suspended {
        next.suspension = None;
    }
    Ok(t)
}

/// A local action: `edit` the transfer, move it along the table on `kind` sent, and build
/// the message.
pub(super) fn act(
    t: &Transfer,
    kind: MessageKind,
    ctx: &Ctx<'_>,
    edit: impl FnOnce(&mut Transfer),
) -> Result<Step, Refusal> {
    let mut next = t.clone();
    edit(&mut next);
    let transition = transit(&mut next, Cause::Sent(kind), ctx)?;
    let out = build_outbound(&next, kind)?;
    next.last_sent = Some(out.clone());
    next.last_received = None;
    next.last_received_id = None;
    next.revision += 1;
    Ok(Step { next, transitions: vec![transition], reply: None, outbound: Some(out), changed: true })
}

/// Refuses an address a start must not carry: the consumer's, and the provider's in a push
/// transfer, whose address the consumer gave.
pub(super) fn check_start_address(t: &Transfer, address: Option<&DataAddress>) -> Result<(), Refusal> {
    let refused = |why: &str| Err(refuse(Code::Field, why).at("/dataAddress").citing(clause::TRANSFER_START));
    match (t.role, t.push, address) {
        (Role::Consumer, _, Some(_)) => refused("a consumer's start carries no `dataAddress`"),
        (Role::Provider, true, Some(_)) => {
            refused("a push transfer's start carries no `dataAddress`: the consumer's request gave it")
        }
        (Role::Provider, false, None) if t.state == State::Requested => {
            refused("a pull transfer's first start needs a `dataAddress` for the consumer to read from")
        }
        _ => Ok(()),
    }
}

impl Transfer {
    /// Pauses a STARTED transfer `[DSP §9.2.3]`. SUSPENDED.
    ///
    /// # Errors
    ///
    /// `process.transition` from any other state, `process.terminal` once ended.
    pub fn suspend(&self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        act(self, MessageKind::Suspension, ctx, |t| {
            t.suspension = Some(Notice { by: t.role, code: reason.code, reason: reason.reason });
        })
    }

    /// Resumes a SUSPENDED transfer with a start message `[DSP §9.2.2]`. STARTED.
    ///
    /// Either side may resume, whoever suspended. A provider of a pull transfer may give a
    /// new address (a fresh token); `None` keeps the current one.
    ///
    /// # Errors
    ///
    /// `process.transition` unless SUSPENDED; `decode.field` for an address from the
    /// consumer or in a push transfer.
    pub fn resume(&self, data_address: Option<DataAddress>, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        if self.state.is_terminal() {
            return Err(refuse(Code::Terminal, format!("the transfer is {}; nothing follows", self.state)));
        }
        if self.state != State::Suspended {
            return Err(refuse(Code::Transition, format!("a {} in {} cannot resume", self.role, self.state)));
        }
        check_start_address(self, data_address.as_ref())?;
        act(self, MessageKind::Start, ctx, |t| {
            if data_address.is_some() {
                t.data_address = data_address;
            }
        })
    }

    /// Completes a STARTED transfer `[DSP §9.2.4]`. COMPLETED.
    ///
    /// # Errors
    ///
    /// `process.transition` from any other state, `process.terminal` once ended.
    pub fn complete(&self, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        act(self, MessageKind::Completion, ctx, |_| {})
    }

    /// Ends the transfer from REQUESTED, STARTED or SUSPENDED `[DSP §9.2.5]`. TERMINATED.
    ///
    /// While the provider's process id is unknown — a request never answered — there is
    /// nobody to address: the transfer ends here, with no message to send.
    ///
    /// # Errors
    ///
    /// `process.terminal` when it has already ended.
    pub fn terminate(&self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        let record = |t: &mut Transfer| {
            t.termination = Some(Notice { by: t.role, code: reason.code, reason: reason.reason });
        };
        if self.peer_pid().is_some() {
            return act(self, MessageKind::Termination, ctx, record);
        }
        let mut next = self.clone();
        record(&mut next);
        let transition = transit(&mut next, Cause::Sent(MessageKind::Termination), ctx)?;
        next.last_sent = None;
        next.last_received = None;
        next.last_received_id = None;
        next.revision += 1;
        Ok(Step { next, transitions: vec![transition], reply: None, outbound: None, changed: true })
    }
}

/// The answer to `GET /transfers/:pid` `[DSP §10.2.1]`, given the transfer stored under
/// `pid` or none: 200 with the state for the counterparty.
///
/// # Errors
///
/// `process.unknown` when there is none and `process.not-owner` when it is bound to another
/// participant: the same 404 to the peer.
pub fn query(current: Option<&Transfer>, from: &Participant) -> Result<Reply, Refusal> {
    let Some(t) = current else {
        return Err(refuse(Code::Unknown, "no stored transfer under that id").citing(clause::TRANSFER_QUERY));
    };
    if from.id() != &t.counterparty {
        return Err(not_owner(t, from).citing(clause::TRANSFER_QUERY));
    }
    ack(t, 200)
}

fn pids(t: &Transfer) -> Result<(ProviderPid, ConsumerPid), Refusal> {
    match (&t.provider_pid, &t.consumer_pid) {
        (Some(p), Some(c)) => Ok((p.clone(), c.clone())),
        _ => Err(refuse(Code::Transition, "the provider's process id is not known yet; wait for its reply")),
    }
}

fn ack(t: &Transfer, status: u16) -> Result<Reply, Refusal> {
    let (provider_pid, consumer_pid) = pids(t)?;
    let body = Message::Ack(TransferAck { provider_pid, consumer_pid, state: t.state }).encode();
    Ok(Reply::new(status, body))
}

fn notice(n: Option<&Notice>) -> (Option<String>, Vec<String>) {
    n.map(|n| (n.code.clone(), n.reason.clone())).unwrap_or_default()
}

fn build_outbound(t: &Transfer, kind: MessageKind) -> Result<Outbound, Refusal> {
    let (provider_pid, consumer_pid) = pids(t)?;
    let path = match t.role {
        Role::Provider => ["transfers", consumer_pid.as_str(), kind.segment()],
        Role::Consumer => ["transfers", provider_pid.as_str(), kind.segment()],
    };
    let url = t.peer_address.join(&path);
    let message = match kind {
        MessageKind::Request => {
            return Err(refuse(Code::Direction, "a request is sent only by `transfer::request`"));
        }
        MessageKind::Start => Message::Start(TransferStart {
            id: None,
            provider_pid,
            consumer_pid,
            data_address: if t.role == Role::Provider && !t.push { t.data_address.clone() } else { None },
        }),
        MessageKind::Suspension => {
            let (code, reason) = notice(t.suspension.as_ref());
            Message::Suspension(TransferNotice { id: None, provider_pid, consumer_pid, code, reason })
        }
        MessageKind::Completion => {
            Message::Completion(TransferCompletion { id: None, provider_pid, consumer_pid })
        }
        MessageKind::Termination => {
            let (code, reason) = notice(t.termination.as_ref());
            Message::Termination(TransferNotice { id: None, provider_pid, consumer_pid, code, reason })
        }
    };
    Ok(Outbound { url, body: message.encode(), audience: t.counterparty.clone(), kind })
}
