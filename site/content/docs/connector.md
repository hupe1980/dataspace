+++
title = "A connector"
description = "What a caller adds around the crate: HTTP, identity, storage, sending, deciding. The example connector, and the DSP TCK against it."
weight = 40
+++

The crate never opens a socket. A connector is the crate plus five things you bring:
an HTTP server and client, the identity of whoever calls, a store, a way to send what a step
says to send, and the decisions a party owes. [`examples/connector`][example] is all of that
in one small program, and it is what the [DSP TCK](#the-dsp-tck) runs against.

## Run it

```bash
just connector                     # localhost:8080, protocol at http://localhost:8080/dsp
```

Two of them negotiate and transfer with each other:

```bash
DSP_LISTEN=127.0.0.1:8081 DSP_BASE=http://localhost:8081/dsp DSP_ID=did:web:provider \
  DSP_PEERS='did:web:consumer=s3cret' DSP_ALLOW_HTTP=1 just connector
DSP_LISTEN=127.0.0.1:8082 DSP_BASE=http://localhost:8082/dsp DSP_ID=did:web:consumer \
  DSP_PEERS='did:web:provider=s3cret' DSP_ALLOW_HTTP=1 just connector

curl -X POST localhost:8082/api/negotiations -d '{"providerId":"did:web:provider",
  "connectorAddress":"http://localhost:8081/dsp","offerId":"urn:offer:weather","datasetId":"urn:dataset:weather"}'
curl localhost:8082/api/negotiations      # FINALIZED, with the agreement's id
curl -X POST localhost:8082/api/transfers -d '{"providerId":"did:web:provider",
  "connectorAddress":"http://localhost:8081/dsp","agreementId":"<agreement>","format":"HttpData-PULL"}'
```

Each connector logs every transition: `provider negotiation urn:uuid:…: REQUESTED → AGREED,
sent agreement`.

The example's own test does the same: two connectors on ephemeral ports negotiate and start a
transfer over HTTP (`cargo test` in `examples/connector`, part of `just ci`).

| Variable | Default | |
|---|---|---|
| `DSP_LISTEN` | `127.0.0.1:8080` | where to listen |
| `DSP_BASE` | `http://localhost:8080/dsp` | the public protocol address |
| `DSP_ID` | `did:web:localhost%3A8080` | this connector's participant id |
| `DSP_PEERS` | – | `participant=token;…`: the bearer token each peer shares |
| `DSP_ALLOW_HTTP` | – | `1`: admit callback addresses on plain HTTP |
| `DSP_TCK` | – | `1`: play the connector under test of the DSP TCK |

## What the caller adds

**HTTP.** One route per protocol endpoint, under the base address; `GET
/.well-known/dspace-version` on the host. The body is read up to one byte more than
`Limits::max_message_bytes`, so that the decoder refuses a longer one as `decode.too-large`.

**Identity.** `Participant::authenticated` takes the id your authentication established —
here, the peer whose shared bearer token the request carries. Your dataspace's identity layer
(Decentralized Claims Protocol, OAuth 2 client credentials) goes in the same place. A request
without a known token is `401`, before the crate sees it.

**The path and the body.** A message under `/negotiations/{pid}/…` must name that process:
the connector compares the path's id with `Message::lookup` and answers anything else as an
unknown process, with the 404 of `negotiation::query(None, …)`.

**Storage.** A step's `next()` is stored as a snapshot only when it `changed()`, with
compare-and-swap on the revision; a conflict is `503`, which a peer retries. Only then does
`persisted()` hand out the reply and the message to send.

**Sending.** The committed message is sent with the token for its `audience()`, and sent
again on `404`, `409`, `429` and `5xx`: the receiver answers a copy as it answered the
original. A `201` or `200` body that is an acknowledgement goes back through `receive` — it
carries the peer's process id.

**Deciding.** When a step leaves a decision pending, a `Policy` says what to do:

{% <rust> %}
```rust,ignore
impl Policy for Trade {
    fn negotiation(&self, c: &Connector, n: &Negotiation, event: Event<Transition>) -> Vec<Act> {
        let Event::Received(t) = event else { return vec![] };
        match (n.role(), t.cause) {
            (Role::Provider, Received(K::Request)) if c.catalog_offer(n).is_some() => vec![Act::Agree],
            (Role::Provider, Received(K::Request)) => vec![Act::Terminate],
            (Role::Provider, Received(K::Accepted)) => vec![Act::Agree],
            (Role::Provider, Received(K::Verification)) => vec![Act::Finalize],
            (Role::Consumer, Received(K::Offer)) => vec![Act::Accept],
            (Role::Consumer, Received(K::Agreement)) => vec![Act::Verify],
            _ => vec![],
        }
    }
    // …
}
```
{% </rust> %}

`Trade` agrees to what the catalog offers — `RequestDecision::agree` refuses anything else —
and starts every transfer with a fresh token. A connector acts a moment after it answered:
the peer moves on only once it has the answer.

## The DSP TCK

The [Dataspace Protocol TCK](https://github.com/eclipse-dataspacetck/dsp-tck) plays one side
of each protocol and expects the connector to play the other, test by test. With `DSP_TCK=1`
the example connector lists the TCK's datasets, holds the agreements its transfer tests
assume, and follows a script keyed by the dataset or agreement each test uses: offer here,
terminate there. The refusals the negative tests expect come from the crate unchanged.

```bash
just tck        # needs Docker
```

`just tck` runs [`tests/tck.rs`][tck], a Rust test that drives everything through
[testcontainers](https://crates.io/crates/testcontainers). It starts the connector in TCK
mode and runs the TCK image, pinned by digest, which reaches the connector as
`host.docker.internal`. The TCK's container exits 0 whatever its tests found, so the test
reads the report instead and fails unless it says `Failed tests: 0`.

CI runs the same test on every push. All 65 tests pass: the version document, the catalog,
the contract negotiation and the transfer process, with the connector as provider and as
consumer. The TCK's configuration is [`tck.properties`][properties].

[example]: https://github.com/hupe1980/dataspace/tree/main/examples/connector
[properties]: https://github.com/hupe1980/dataspace/blob/main/examples/connector/tck.properties
[tck]: https://github.com/hupe1980/dataspace/blob/main/examples/connector/tests/tck.rs
