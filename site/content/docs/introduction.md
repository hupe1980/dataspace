+++
title = "Introduction"
description = "What the Dataspace Protocol is, what a sans-I/O implementation of it does, and the five things a connector adds around this crate."
weight = 5
+++

## The Dataspace Protocol in one page

A **data space** lets organisations share data without handing it over on trust: every
exchange runs under a machine-readable contract that both sides agreed to first. The
[Eclipse Dataspace Protocol][dsp] (DSP) is the wire protocol for that. Two **participants**
talk to each other, one as **provider** (it holds the data) and one as **consumer** (it
wants it), through three protocols over HTTPS and JSON-LD:

| Protocol | The question it answers | Ends in |
|---|---|---|
| [Catalog](@/docs/catalog.md) | What data do you have, and on what terms? | a DCAT catalog of datasets, each with ODRL **offers** |
| [Contract negotiation](@/docs/negotiation.md) | Will you give me this dataset under these terms? | an **agreement**, signed off by both (FINALIZED) |
| [Transfer process](@/docs/transfer.md) | Send it to me under that agreement. | a **data address** and token to pull from, or a push to yours |

A fourth document, `/.well-known/dspace-version`, says which protocol versions a connector
speaks. The terms themselves are [ODRL policies](@/docs/policy.md): permissions,
prohibitions and duties, each with constraints such as "purpose is research".

Both negotiation and transfer are **state machines** that live on both sides at once. Each
side keeps its own copy of the process, keyed by its own process id (`providerPid`,
`consumerPid`), and every message moves both copies one step. The specification lists every
allowed step; the [state machines](@/docs/state-machines.md) page shows them per role.

## Sans-I/O: the protocol as a pure function

This crate implements the protocol and nothing around it. It never opens a socket, reads a
clock, draws a random number or touches a file. Every message is one function call:

```text
  stored state ─┐
  message ──────┼─▶ receive ─▶ Step ─▶ store next() ─▶ persisted() ─▶ reply() → HTTP response
  sender ───────┤                     (compare-and-swap)              outbound() → POST to peer
  Ctx ──────────┘   time, random bytes, callback policy
```

That buys three things. The same code serves any HTTP stack, async or blocking, and runs in
`no_std`. Every rule of the protocol is testable without a network: the crate's tests drive
both roles through every row of every table. And a crash can never lose a message the
peer was told about, because a step hands out what to send only after you stored its result.

## A provider's handler, whole

{% <rust> %}
```rust
use dataspace::negotiation::{self, Inbound, Message};
use dataspace::{Ctx, Limits, Lookup, Participant, Role};
# use dataspace::negotiation::Negotiation;
# use std::collections::BTreeMap;
# #[derive(Default)]
# struct Store(BTreeMap<String, String>);
# impl Store {
#     fn load(&self, pid: &str) -> Option<Negotiation> {
#         self.0.get(pid).and_then(|s| Negotiation::from_snapshot(s).ok())
#     }
#     fn load_by_peer(&self, from: &Participant, peer_pid: &str) -> Option<Negotiation> {
#         self.0.values().filter_map(|s| Negotiation::from_snapshot(s).ok())
#             .find(|n| n.counterparty() == from.id() && n.peer_pid() == Some(peer_pid))
#     }
#     /// Compare-and-swap on the revision.
#     fn save(&mut self, n: &Negotiation) -> bool {
#         let pid = n.local_pid().unwrap_or_default().to_owned();
#         let stored = self.load(&pid).map_or(0, |s| s.revision());
#         if stored + 1 != n.revision() && stored != 0 { return false; }
#         self.0.insert(pid, n.to_snapshot());
#         true
#     }
# }
# mod outbox { pub fn post(_: &str, _: &str, _: &dataspace::id::ParticipantId) {} }

/// POST /negotiations/…, as a provider: one request, one step. Answers (status, body).
fn handle(store: &mut Store, from: Participant, body: &[u8], ctx: &Ctx) -> (u16, String) {
    // 1. Decode strictly: exactly the 2025-1 context, every field typed.
    let message = match Message::decode(body, &Limits::default()) {
        Ok(message) => message,
        Err(refusal) => return (refusal.status(), refusal.peer_reply().body().into()),
    };
    // 2. Load the process the message names.
    let current = match message.lookup(Role::Provider) {
        Some(Lookup::Local(pid)) => store.load(pid),
        Some(Lookup::Peer(peer_pid)) => store.load_by_peer(&from, peer_pid),
        _ => None,
    };
    // 3. One pure step: the next state, the reply, perhaps a message to send.
    let step = match negotiation::receive(current.as_ref(), Inbound { from: &from, message }, ctx) {
        Ok(step) => step,
        Err(refusal) => return (refusal.status(), refusal.peer_reply().body().into()),
    };
    // 4. Store first. A conflict means another request won: the peer retries.
    if step.changed() && !store.save(step.next()) {
        return (503, String::new());
    }
    let committed = step.persisted();
    // 5. Send what the step says to send, with your client and your retries.
    if let Some(out) = committed.outbound() {
        outbox::post(out.url(), out.body(), out.audience());
    }
    committed.reply().map_or((200, String::new()), |r| (r.status(), r.body().into()))
}
# let local: dataspace::id::ParticipantId = "did:web:provider.example".parse()?;
# let ctx = Ctx { now: "2026-01-01T00:00:00Z".parse()?, entropy: [7; 32], local: &local,
#                 callbacks: &dataspace::callback::https_only };
# let from = Participant::authenticated("did:web:consumer.example".parse()?);
# let (status, _) = handle(&mut Store::default(), from, b"{}", &ctx);
# assert_eq!(status, 400);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

Where a step leaves a decision to you — agree or offer something else, start the transfer or
not — the process says so through `pending()`, and you act on it with the same five steps
later: in the same request, from a job queue, or after a person decided.

## What you bring

| | The crate | You |
|---|---|---|
| **HTTP** | the body of every response and request, its status, the URL to POST to | the server, the client, retries |
| **Identity** | `Participant::authenticated(id)`: binds every process to who started it | verifying the caller: DCP, OAuth 2, mTLS, a shared token |
| **Storage** | a versioned snapshot per process, and its revision | a store with compare-and-swap |
| **Time and randomness** | `Ctx { now, entropy, … }` | the clock and a CSPRNG |
| **Decisions** | `pending()` names the decision and offers only the moves the protocol allows | your business rules: which offer, which consumer, which data address |

[A connector](@/docs/connector.md) shows all five in one small program, which the protocol's
test kit runs against in CI.

## Words used in these guides

- **Process id** (`providerPid`, `consumerPid`): each side's own name for a negotiation or
  transfer. Messages carry both once both are known.
- **Callback address**: where a participant wants messages about a process sent. The crate
  admits one only through your callback policy (HTTPS only, by default).
- **Offer, agreement**: an ODRL policy a provider offers for a dataset, and the one both sides
  sign off; the agreement is what a transfer runs under.
- **Snapshot**: a process as versioned JSON, for your store; `from_snapshot` reads it back.
- **Refusal**: a message or action the crate rejects, with a code (`process.transition`), the
  HTTP status, the clause of the specification it enforces, and a reply for the peer that
  reveals nothing it did not send. The [refusal index](@/docs/refusals.md) lists them all.

[dsp]: https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/
