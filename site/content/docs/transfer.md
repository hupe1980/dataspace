+++
title = "Transfer process"
description = "Move data under a finalized agreement, push or pull: request, start, suspend, resume, complete."
weight = 30
+++

A transfer process moves the data an agreement covers. It has five states — REQUESTED,
STARTED, SUSPENDED, COMPLETED, TERMINATED — and starts only from a FINALIZED
[negotiation](@/docs/negotiation.md). The loop is the negotiation's, with one more input.

## The loop

{% <rust> %}
```rust
# use dataspace::id::{AgreementId, ParticipantId};
# use dataspace::negotiation::Negotiation;
# use dataspace::transfer::Transfer;
# use dataspace::{Refusal, Role, Timestamp};
# type Error = Box<dyn std::error::Error>;
# #[derive(Debug)]
# struct Answered;
# impl std::fmt::Display for Answered {
#     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("answered") }
# }
# impl std::error::Error for Answered {}
# fn respond<R>(_: R) -> Answered { Answered }
# fn log(_: &Refusal) {}
# fn verify_token(_: &()) -> Result<ParticipantId, Error> { Ok("did:web:consumer.example".parse()?) }
# struct Transfers;
# impl Transfers {
#     fn load(&self, _: &str) -> Result<Option<Transfer>, Error> { Ok(None) }
#     fn find(&self, _: &ParticipantId, _: &str) -> Result<Option<Transfer>, Error> { Ok(None) }
#     fn compare_and_swap(&self, _: &Transfer) -> Result<(), Error> { Ok(()) }
# }
# struct Negotiations(Negotiation);
# impl Negotiations {
#     fn by_agreement(&self, _: &AgreementId) -> Result<Option<Negotiation>, Error> { Ok(Some(self.0.clone())) }
# }
# struct Outbox;
# impl Outbox {
#     fn post<T>(&self, _: Option<&T>) {}
# }
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
# let body = pair.in_flight()[0].body().as_bytes().to_vec();
# let (transfers, negotiations) = (Transfers, Negotiations(pair.provider(&ppid)?));
# let (outbox, headers, my_role) = (Outbox, (), Role::Provider);
# let my_id = pair.provider_id().clone();
# let (now, entropy) = (Timestamp::from_unix_millis(1_767_225_900_000), [7; 32]);
use dataspace::{Ctx, Limits, Lookup, Participant};
use dataspace::transfer::{self, Inbound, Message};

let message = Message::decode(&body, &Limits::default())
    .map_err(|refusal| respond(refusal.peer_reply()))?;          // a TransferError
let from = Participant::authenticated(verify_token(&headers)?);
let current = match message.lookup(my_role) {
    Some(Lookup::Local(pid)) => transfers.load(pid)?,
    Some(Lookup::Peer(pid)) => transfers.find(from.id(), pid)?,   // a repeated request
    _ => None,
};
// A request names its agreement: find the negotiation that holds it.
let negotiation = match message.agreement_id() {
    Some(id) => negotiations.by_agreement(id)?,
    None => None,
};
let ctx = Ctx { now, entropy, local: &my_id, callbacks: &dataspace::callback::https_only };

let step = transfer::receive(current.as_ref(), Inbound { from: &from, message, negotiation: negotiation.as_ref() }, &ctx)
    .map_err(|refusal| { log(&refusal); respond(refusal.peer_reply()) })?;
if step.changed() {
    transfers.compare_and_swap(step.next())?;
}
let done = step.persisted();
outbox.post(done.outbound());
respond(done.reply());
# assert_eq!(done.reply().map(|r| r.status()), Some(201));
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

The provider accepts a request only with a negotiation it holds **as provider**,
**FINALIZED**, **with the sender**, whose agreement the request names. Anything else — no
negotiation, another participant's, one still in AGREED, one with another agreement — is
refused with `transfer.agreement`, and the peer gets the same answer in every case: it
cannot probe which agreements exist. The transfer's dataset comes from the agreement, never
from the request.

## Requesting

{% <rust> %}
```rust
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# let finalized = pair.consumer(&cpid)?;
# let ctx = dataspace::Ctx {
#     now: dataspace::Timestamp::from_unix_millis(1_767_225_900_000),
#     entropy: [7; 32],
#     local: pair.consumer_id(),
#     callbacks: &dataspace::callback::https_only,
# };
use dataspace::transfer::{self, Request};

let step = transfer::request(Request {
    negotiation: &finalized,                  // the consumer's own, FINALIZED
    format: "HttpData-PULL".into(),
    data_address: None,                       // pull; Some(address) for push
    callback: "https://consumer.example/dsp".parse()?,
}, &ctx)?;
# assert_eq!(step.next().state(), transfer::State::Requested);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

The provider, its address and the agreement come from the negotiation. A negotiation that is
not the consumer's FINALIZED one is refused before anything is sent.

## Push or pull

A request **with** a data address is push: the provider sends the data there. **Without**
one it is pull: the provider's start carries the address and token the consumer reads from.

{% <rust> %}
```rust
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
# pair.deliver_all()?;
# let t = pair.provider_transfer(&pair.provider_transfer_pid().ok_or("no transfer")?)?;
# let token = "TOKEN-ABCDEFG";
# let ctx = dataspace::Ctx {
#     now: dataspace::Timestamp::from_unix_millis(1_767_225_900_000),
#     entropy: [7; 32],
#     local: pair.provider_id(),
#     callbacks: &dataspace::callback::https_only,
# };
use dataspace::Secret;
use dataspace::transfer::{DataAddress, Pending};

let address = DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
    .with_endpoint("https://provider.example/data/42")
    .with_property("authorization", Secret::new(token))
    .with_property("authType", Secret::new("bearer"));

let Some(Pending::Request(d)) = t.pending() else { return Err("nothing to decide".into()) };
let step = d.start(Some(address), &ctx)?;                       // pull: the address is required
# assert_eq!(step.next().state(), dataspace::transfer::State::Started);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

Before starting, ask the agreement whether it permits the transfer now — see
[policies](@/docs/policy.md):

{% <rust> %}
```rust
# use dataspace::policy::{Facts, Verdict};
# use dataspace::transfer::{DataAddress, Pending, Reason};
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# let negotiation = pair.provider(&ppid)?;
# pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
# pair.deliver_all()?;
# let t = pair.provider_transfer(&pair.provider_transfer_pid().ok_or("no transfer")?)?;
# let Some(Pending::Request(d)) = t.pending() else { unreachable!() };
# let address = DataAddress::new("https://w3id.org/idsa/v4.1/HTTP").with_endpoint("https://provider.example/data/42");
# let (now, purpose) = (dataspace::Timestamp::from_unix_millis(1_767_225_900_000), "research");
# let ctx = dataspace::Ctx {
#     now: dataspace::Timestamp::from_unix_millis(1_767_225_900_000),
#     entropy: [7; 32],
#     local: pair.provider_id(),
#     callbacks: &dataspace::callback::https_only,
# };
let agreement = negotiation.agreement().expect("FINALIZED");
let step = match agreement.terms().evaluate("use", &Facts::at(now).with("purpose", purpose)) {
    Verdict::Permit { duties } => d.start(Some(address), &ctx),   // and track the duties
    Verdict::Deny(why) | Verdict::Unknown(why) => t.terminate(Reason::new(why.to_string()), &ctx),
}?;
# assert_eq!(step.next().state(), dataspace::transfer::State::Started);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

A pull transfer's first start without an address is refused, locally and on receipt
(`decode.field`, `[DSP §9.2.2]`). A push transfer's start carries none; the consumer gave it.

## Suspend, resume, complete, terminate

{% <rust> %}
```rust
# use dataspace::transfer::{DataAddress, Pending, Reason, State};
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
# pair.deliver_all()?;
# let tpid = pair.provider_transfer_pid().ok_or("no transfer")?;
# pair.provider_transfer_acts(&tpid, |t, ctx| match t.pending() {
#     Some(Pending::Request(d)) => d.start(Some(DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")), ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# let started = pair.provider_transfer(&tpid)?;
# let ctx = dataspace::Ctx {
#     now: dataspace::Timestamp::from_unix_millis(1_767_225_900_000),
#     entropy: [7; 32],
#     local: pair.provider_id(),
#     callbacks: &dataspace::callback::https_only,
# };
# let t = &started;
let step = t.suspend(Reason::new("Maintenance window."), &ctx)?;   // STARTED → SUSPENDED
# assert_eq!(step.next().state(), State::Suspended);
# let suspended = step.next().clone();
# let t = &suspended;
let step = t.resume(None, &ctx)?;                                   // SUSPENDED → STARTED
# assert_eq!(step.next().state(), State::Started);
# let t = &started;
let step = t.complete(&ctx)?;                                       // STARTED → COMPLETED
# assert_eq!(step.next().state(), State::Completed);
let step = t.terminate(Reason::new("Contract ended."), &ctx)?;      // from any non-final state
# assert_eq!(step.next().state(), State::Terminated);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

Either side may do each of them, as the state machine of `[DSP §9.1.3]` allows: a consumer
may resume what the provider suspended. `suspension()` says who suspended and why. A pull
provider may resume with a fresh address — a new token — or `None` to keep the current one.
A request never answered ends locally, with nothing to send.

## Tokens

Every endpoint property value is a `Secret`: its `Debug` output is `Secret(..)`, and it is
cleared from memory when dropped. No `Debug` output of a transfer, a step, an outbound
message or a data address shows one; `expose()` is the one way to read it, for the request
to the data plane.

The token is in two places by necessity: the encoded message to the peer, and the full
snapshot. Treat the transfer store as the secret it holds. For logs and bug reports,
`to_snapshot_redacted()` writes the snapshot without property values or message bodies;
`from_snapshot` refuses it.

## Lost replies

A consumer that lost the reply to its request sends it again. The provider finds the
transfer by the sender and `consumerPid` (`Lookup::Peer`) and answers `201` with the
current state — and once started, sends its start message again, as `[DSP §9.2.1]` asks. A
request that reuses the `consumerPid` with another agreement, format or address is refused
with `process.pid-reused` (409). Copies of the other messages are answered `200` with
nothing changed, as in the negotiation.

## State queries

`GET /transfers/:pid` (and `GET /negotiations/:pid`) is one call:

{% <rust> %}
```rust
# use dataspace::transfer::{self, Transfer};
# use dataspace::Participant;
# #[derive(Debug)]
# struct Answered;
# impl std::fmt::Display for Answered {
#     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("answered") }
# }
# impl std::error::Error for Answered {}
# fn respond<R>(_: R) -> Answered { Answered }
# use dataspace::negotiation::Pending as Decision;
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
# let mut pair = dataspace::testing::Pair::new();
# let cpid = pair.consumer_requests(offer.clone())?;
# pair.deliver_all()?;
# let ppid = pair.provider_pid().ok_or("no negotiation")?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Request(d)) => d.agree(&offer, ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
#     Some(Decision::Agreement(d)) => d.verify(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.provider_acts(&ppid, |n, ctx| match n.pending() {
#     Some(Decision::Verified(d)) => d.finalize(ctx),
#     _ => unreachable!(),
# })?;
# pair.deliver_all()?;
# pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
# pair.deliver_all()?;
# let pid = pair.provider_transfer_pid().ok_or("no transfer")?;
# struct Transfers(Transfer);
# impl Transfers {
#     fn load(&self, _: &str) -> Result<Option<Transfer>, Box<dyn std::error::Error>> { Ok(Some(self.0.clone())) }
# }
# let transfers = Transfers(pair.provider_transfer(&pid)?);
# let pid = pid.as_str();
# let from = Participant::authenticated(pair.consumer_id().clone());
let reply = transfer::query(transfers.load(pid)?.as_ref(), &from)
    .unwrap_or_else(|refusal| refusal.peer_reply());
# assert_eq!(reply.status(), 200);
respond(reply);   // 200 with the state, or the same 404 for unknown and not yours
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

## Refusals

A transfer refusal cites the transfer clauses (`[DSP §9]`, `[DSP §10]`) and renders a
`TransferError`. Beyond the codes of the [negotiation guide](@/docs/negotiation.md#refusals):

| Code | Status | When |
|---|---|---|
| `transfer.agreement` | 400 | no FINALIZED agreement of the sender with this id |
| `process.pid-reused` | 409 | a request reuses a `consumerPid` with other content |
| `decode.field` | 400 | a pull transfer's first start without an address, an address where none belongs |

## Storing

`Transfer::to_snapshot()` is versioned JSON, `{"v":1,"type":"TransferProcess",…}`. Store it
under `local_pid()` with `revision()`, and index it by `counterparty()` and `peer_pid()` for
repeated requests. `from_snapshot` checks the invariants: a started transfer has both
process ids and an address, a suspension is recorded exactly while SUSPENDED, a termination
exactly when TERMINATED.

## Testing

`testing::Pair` runs transfers too: `consumer_requests_transfer`, `provider_transfer_acts`,
`consumer_transfer_acts`, `consumer_transfer`, `provider_transfer`. A provider finds the
negotiation for a request by its agreement id, as your index would.
