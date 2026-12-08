+++
title = "Contract negotiation"
description = "Negotiate a contract as a provider or a consumer: decode, step, store, send."
weight = 20
+++

A contract negotiation moves through seven states, from REQUESTED or OFFERED to FINALIZED
or TERMINATED. dataspace gives each party one pure function per message; your connector
carries the bytes.

## The loop

Every inbound message takes the same five lines, whatever HTTP server you use:

{% <rust> %}
```rust
# use dataspace::id::ParticipantId;
# use dataspace::negotiation::{Negotiation, Request};
# use dataspace::policy::{MessageOffer, Rule};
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
# struct Store;
# impl Store {
#     fn load(&self, _: &str) -> Result<Option<Negotiation>, Error> { Ok(None) }
#     fn find(&self, _: &ParticipantId, _: &str) -> Result<Option<Negotiation>, Error> { Ok(None) }
#     fn compare_and_swap(&self, _: &Negotiation) -> Result<(), Error> { Ok(()) }
# }
# struct Outbox;
# impl Outbox {
#     fn post<T>(&self, _: Option<&T>) {}
# }
# let (store, outbox, headers, my_role) = (Store, Outbox, (), Role::Provider);
# let my_id: ParticipantId = "did:web:provider.example".parse()?;
# let (now, entropy) = (Timestamp::from_unix_millis(1_767_225_600_000), [7; 32]);
# // The consumer's request, as it arrives.
# let consumer: ParticipantId = "did:web:consumer.example".parse()?;
# let sent = dataspace::negotiation::request(
#     Request {
#         offer: MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#             .permit(Rule::new("use")),
#         provider: my_id.clone(),
#         provider_address: "https://provider.example/dsp".parse()?,
#         callback: "https://consumer.example/dsp".parse()?,
#     },
#     &dataspace::Ctx { now, entropy: [1; 32], local: &consumer, callbacks: &dataspace::callback::https_only },
# )?;
# let body = sent.persisted().outbound().ok_or("nothing sent")?.body().as_bytes().to_vec();
use dataspace::{Ctx, Limits, Lookup, Participant};
use dataspace::negotiation::{self, Inbound, Message};

let message = Message::decode(&body, &Limits::default())
    .map_err(|refusal| respond(refusal.peer_reply()))?;          // 400/413, with the clause
let from = Participant::authenticated(verify_token(&headers)?);   // your authentication
let current = match message.lookup(my_role) {
    Some(Lookup::Local(pid)) => store.load(pid)?,                 // your process id
    Some(Lookup::Peer(pid)) => store.find(from.id(), pid)?,       // a starting message
    _ => None,
};
let ctx = Ctx { now, entropy, local: &my_id, callbacks: &dataspace::callback::https_only };

let step = negotiation::receive(current.as_ref(), Inbound { from: &from, message }, &ctx)
    .map_err(|refusal| { log(&refusal); respond(refusal.peer_reply()) })?;
if step.changed() {
    store.compare_and_swap(step.next())?;   // revision n-1 → n; refuse if another step won
}
let done = step.persisted();                // only now: what to answer and what to send
outbox.post(done.outbound());           // POST with a token for `outbound.audience()`
respond(done.reply());
# assert_eq!(done.reply().map(|r| r.status()), Some(201));
# Ok::<(), Error>(())
```
{% </rust> %}

- `now` and `entropy` (32 fresh random bytes) come from you: the crate reads no clock and
  draws no random number.
- `callbacks` decides whether to call back an address a peer names when it starts a
  negotiation. `https_only` is the place to start; add an allow-list or an address check
  against internal networks.
- `Message::lookup` says how to find the negotiation. Usually it is your own process id
  (`Lookup::Local`). A request without `providerPid` or an offer without `consumerPid`
  starts a negotiation and carries only the sender's id (`Lookup::Peer`): look for one you
  stored for this sender with that `peer_pid()` — it exists only when the message is a
  retransmission — and pass `None` otherwise.
- `receive` refuses a body that names another process, and a sender that is not the
  negotiation's counterparty, both as 404.

## Starting a negotiation

{% <rust> %}
```rust
# use dataspace::policy::{MessageOffer, Rule};
# use dataspace::{Ctx, Timestamp};
# let offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use"));
# let provider_id = "did:web:provider.example".parse()?;
# let my_id = "did:web:consumer.example".parse()?;
# let ctx = Ctx {
#     now: Timestamp::from_unix_millis(1_767_225_600_000),
#     entropy: [7; 32],
#     local: &my_id,
#     callbacks: &dataspace::callback::https_only,
# };
use dataspace::negotiation::{self, Request};

let step = negotiation::request(Request {
    offer,                                   // from the provider's catalog
    provider: provider_id,
    provider_address: "https://provider.example/dsp".parse()?,
    callback: "https://consumer.example/dsp".parse()?,
}, &ctx)?;
# assert_eq!(step.next().state(), negotiation::State::Requested);
# assert!(step.persisted().outbound().is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

The step stores a consumer negotiation in REQUESTED and sends the request. Feed the
provider's `201` reply back through `receive`: it fills in the provider's process id. If the
provider's next message arrives first, that fills it in instead, and the late reply changes
nothing (`step.changed()` is `false`). `negotiation::offer` starts from the provider's side
the same way.

## Lost replies

Networks lose replies. `Negotiation::retransmit()` returns the last message this party sent;
send it again until the peer acknowledges it. The receiving side answers a copy as it
answered the original — `201` for a message that started the negotiation, `200` otherwise —
with the current state, no second negotiation and a step whose `changed()` is `false`: no
store write.

A copy is the same kind of message as the last one received, with the same `@id` (or none)
and the same content (the same offer, agreement or termination), while the receiver has sent
nothing since. Two messages with different `@id`s are two messages, even with equal content. Anything else
goes through the transition table. A starting message that reuses a process id with other
terms is refused with `process.pid-reused` (409); once the negotiation has moved on, with
`process.transition`.

## Decisions

Where the specification expects a party to judge, the stored negotiation has a pending
decision. It can wait for hours, across restarts:

{% <rust> %}
```rust
# use dataspace::policy::{MessageOffer, Rule};
# use dataspace::{Ctx, Timestamp};
# let catalog_offer = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use"));
# let mut pair = dataspace::testing::Pair::new();
# pair.consumer_requests(catalog_offer.clone())?;
# pair.deliver_all()?;
# let negotiation = pair.provider(&pair.provider_pid().ok_or("no negotiation")?)?;
# let ctx = Ctx {
#     now: Timestamp::from_unix_millis(1_767_225_660_000),
#     entropy: [7; 32],
#     local: pair.provider_id(),
#     callbacks: &dataspace::callback::https_only,
# };
use dataspace::negotiation::{Pending, Reason};

let step = match negotiation.pending() {
    Some(Pending::Request(d)) => d.agree(&catalog_offer, &ctx),     // provider, REQUESTED
    Some(Pending::Accepted(d)) => d.agree(&ctx),                    // provider, ACCEPTED
    Some(Pending::Offer(d)) => d.accept(&ctx),                      // consumer, OFFERED
    Some(Pending::Agreement(d)) => d.verify(&ctx),                  // consumer, AGREED
    Some(Pending::Verified(d)) => d.finalize(&ctx),                 // provider, VERIFIED
    _ => negotiation.terminate(Reason::new("Not available."), &ctx),
}?;
# assert_eq!(step.next().state(), dataspace::negotiation::State::Agreed);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

`RequestDecision::agree` takes the provider's own copy of the offer and refuses with
`negotiation.offer-mismatch` when the consumer's request differs from it: a provider never
agrees to terms it did not offer. After the consumer's verification the provider decides
once more: `finalize`, or `terminate` if it cannot serve the agreement after all.

`terminate` works from every state that has not ended. Before the peer's process id is
known — a request or a first offer never answered — there is nobody to address: the
negotiation ends locally, with nothing to send.

## Comparing terms

Offers are compared by meaning, not by the order they were written in:

{% <rust> %}
```rust
# use dataspace::policy::{MessageOffer, Rule};
# macro_rules! log {
#     ($($t:tt)*) => { assert!(format!($($t)*).contains("distribute")) };
# }
# let catalog = MessageOffer::new("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?)
#     .permit(Rule::new("use"));
# let requested = catalog.clone().permit(Rule::new("distribute"));
# assert!(requested.terms().diff(&catalog.terms()).is_some());
match requested.terms().diff(&catalog.terms()) {
    None => {}                              // the same terms
    Some(d) => log!("{d}"),                 // permission: `{"action":"distribute"}` only on the left
}
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

The order of rules, of a rule's constraints, of a permission's duties and of the operands of
`and`, `or` and `xone` does not count; the order inside `andSequence` does (ODRL 2.2), and a rule listed twice is
not the same as listed once. `diff` names the first part that differs — target, profile,
permission, prohibition, obligation — and the rule on each side.

When an agreement arrives, the consumer checks it against the offer under negotiation and
refuses it with `negotiation.agreement-mismatch` (`[DSP §7.2.5]`) when its target or terms
differ, when its `assigner` is not the provider or when its `assignee` is not `Ctx::local`.
Use as participant ids the identifiers your dataspace writes into agreements: the ids you
authenticate peers as, and your own as `Ctx::local`.

A decision's step carries the stored revision plus one. Store it with compare-and-swap and
a decision taken twice on the same stored value is saved once.

## Refusals

A `Refusal` has a stable code, the clause of the specification that requires it, the path of
the offending field and an HTTP status:

```text
decode.field: `operator` not an ODRL operator (at /offer/permission/0/constraint/0/operator) [DSP §7.2.1] https://…
process.transition: a provider in REQUESTED cannot receive a verification message [DSP §8.1.2.1] https://…
```

Log its `Display`; send `peer_reply()` to the peer. The peer's body repeats only the process
ids it sent and a fixed sentence, and "not yours" reads exactly as "does not exist".

| Code | Status | When |
|---|---|---|
| `decode.too-large` | 413 | the body exceeds `Limits::max_message_bytes` |
| `decode.json` | 400 | not a JSON object, nested too deep, or a key repeated |
| `decode.context` | 400 | `@context` is not exactly the 2025-1 context |
| `decode.type` | 400 | `@type` is not a negotiation message (a transfer message, say) |
| `decode.field` | 400 | a field is missing, malformed or forbidden |
| `process.unknown` | 404 | no such negotiation |
| `process.not-owner` | 404 | the negotiation belongs to another participant |
| `process.direction` | 400 | this role never receives this message |
| `process.transition` | 400 | not accepted in the current state |
| `process.terminal` | 400 | the negotiation has ended |
| `process.pid-reused` | 409 | a starting message reuses a process id with other terms |
| `negotiation.offer-mismatch` | 400 | the offer differs from the one it must equal |
| `negotiation.agreement-mismatch` | 400 | a received agreement differs from the offer or names other parties |
| `callback.invalid` | 400 | the callback address is not an absolute URL without userinfo, query, fragment |
| `callback.refused` | 400 | your callback policy refused the address |

The transfer process adds `transfer.agreement`; see the [transfer guide](@/docs/transfer.md#refusals). The [refusal index](@/docs/refusals.md) lists every code with what the peer reads and the clause it cites.

## State queries

`negotiation::query(stored, &from)` answers `GET /negotiations/:pid` `[DSP §8.2.1]`: 200
with the state for the counterparty, and the same 404 for an unknown id and for anyone
else. Pass `None` when nothing is stored under the id.

## Storing

`Negotiation::to_snapshot()` is versioned JSON text, `{"v":1,"type":"Negotiation",…}`. Store
it under `negotiation.local_pid()` with `negotiation.revision()`, and index it by
`counterparty()` and `peer_pid()` for `Lookup::Peer`. `from_snapshot` checks the
version and the invariants (an AGREED negotiation has an agreement, a TERMINATED one a
termination) and refuses a snapshot that fails them.

## Testing your connector

With the `testing` feature, `testing::Pair` runs a consumer and a provider in memory. It
stores every step as a snapshot with compare-and-swap, and delivers messages and replies in
order (`deliver_all`) or in any order you choose (`deliver(i)`), and loses what you tell it
to (`lose(i)`), so races such as a callback that overtakes its reply, or a reply lost and a
message sent again, are one test each.
