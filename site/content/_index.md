+++
title = "dataspace"
template = "index.html"

[[extra.features]]
title = "Both roles, all three protocols"
text = "Catalog, contract negotiation and transfer process, as provider and as consumer, plus the version document. Dataspace Protocol 2025-1."
link = "@/docs/status.md"

[[extra.features]]
title = "Conformance, measured"
text = "The protocol's own test kit, the DSP TCK v1.0.3, runs against the example connector on every push: 65 of 65 tests, both roles."
link = "@/docs/connector.md"

[[extra.features]]
title = "Sans-I/O"
text = "No sockets, clocks or randomness inside. Bring any HTTP stack, async or blocking; the crate is no_std with alloc."
link = "@/docs/introduction.md"

[[extra.features]]
title = "Fail-closed policies"
text = "ODRL 2.2 terms compared by meaning and evaluated to permit, deny or unknown, with the clause that decided. Unknown is never permit."
link = "@/docs/policy.md"

[[extra.features]]
title = "Nothing leaks"
text = "One visibility decision behind every catalog answer, hidden reads as missing, and data-address tokens that never reach a log."
link = "@/docs/catalog.md"

[[extra.features]]
title = "Refusals you can act on"
text = "Every rejection names its code, its HTTP status and the clause of the specification, and tells the peer nothing it did not send."
link = "@/docs/refusals.md"

[[extra.faq]]
q = "What is the Dataspace Protocol?"
a = "The Eclipse Dataspace Protocol (DSP) defines how two participants of a data space find each other's data (catalog), agree on terms of use expressed as ODRL policies (contract negotiation) and move the data under that agreement (transfer process), over HTTPS and JSON-LD. Version 2025-1 is the current release and is on its way to ISO standardisation as ISO/IEC 26450."

[[extra.faq]]
q = "What does sans-I/O mean for this crate?"
a = "Every protocol message is one pure function call: it takes the stored state of a process, the message, the authenticated sender and a context with the time and random bytes, and returns the next state, the HTTP reply and the message to send. The crate never opens a socket, reads a clock or touches a file, so it works with any HTTP server or client, sync or async, and in no_std."

[[extra.faq]]
q = "Is it conformant to the Dataspace Protocol?"
a = "CI runs the Dataspace Protocol TCK v1.0.3, the protocol's official test kit, against the example connector on every push, with the connector as provider and as consumer: version document, catalog, contract negotiation and transfer process. All 65 tests pass."

[[extra.faq]]
q = "How does it relate to Eclipse EDC and other connectors?"
a = "Eclipse EDC is a complete connector framework in Java. dataspace is a protocol library: you embed it in your own Rust service and keep your HTTP stack, identity layer and database. Both speak the same protocol, so they can talk to each other."

[[extra.faq]]
q = "Which identity system does it need?"
a = "Any. The crate takes the participant your authentication established, from the Decentralized Claims Protocol, OAuth 2 client credentials, mTLS or a shared token, and binds every process to it."

[[extra.faq]]
q = "How do I start?"
a = "Run cargo add dataspace, then read the introduction: it explains the protocol in one page and shows a complete provider handler. The example connector in the repository puts HTTP, identity, storage and decisions around the crate in one small program."
+++

{% <rust> %}
```rust
// One request, one step: decode, load, receive, store, send.
let message = Message::decode(body, &Limits::default())?;
let current = store.load(message.lookup(Role::Provider));
let step = negotiation::receive(current.as_ref(), Inbound { from: &peer, message }, &ctx)?;
if step.changed() {
    store.compare_and_swap(step.next())?;
}
let committed = step.persisted();
if let Some(out) = committed.outbound() {
    client.post(out.url(), out.body(), out.audience());
}
respond(committed.reply())
```
{% </rust> %}
