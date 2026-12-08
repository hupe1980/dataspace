# dataspace

**The Eclipse Dataspace Protocol for Rust, sans-I/O: catalog, contract negotiation and
transfer process as state machines, with DCAT 3 catalogs and ODRL 2.2 policies.**

[![crates.io](https://img.shields.io/crates/v/dataspace)](https://crates.io/crates/dataspace)
[![docs.rs](https://img.shields.io/docsrs/dataspace)](https://docs.rs/dataspace)
[![CI](https://github.com/hupe1980/dataspace/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/dataspace/actions/workflows/ci.yml)
[![DSP TCK](https://img.shields.io/badge/DSP%20TCK%20v1.0.3-65%2F65-success)](https://hupe1980.github.io/dataspace/docs/connector/#the-dsp-tck)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)
[![unsafe](https://img.shields.io/badge/unsafe-forbidden-success)](https://github.com/hupe1980/dataspace/blob/main/src/lib.rs)

**[Documentation](https://hupe1980.github.io/dataspace/) · [Introduction](https://hupe1980.github.io/dataspace/docs/introduction/) · [API reference](https://docs.rs/dataspace)**

The [Dataspace Protocol](https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/)
(DSP) is how participants of a data space publish datasets, agree on terms of use and transfer
data under that agreement. `dataspace` implements version 2025-1 for both the provider and
the consumer role, as a library you embed in your own service: it decides, you keep the HTTP
stack, the identity layer and the database.

## Install

```bash
cargo add dataspace
```

`no_std` with `alloc`, MSRV 1.85. The `testing` feature adds `testing::Pair`: a consumer and
a provider in memory, for your tests.

## From catalog to transfer

```rust
use dataspace::catalog::{self, AccessService, Catalog, DataService, Dataset, Distribution, Page};
use dataspace::negotiation::{self, Pending};
use dataspace::policy::{CatalogOffer, Rule};
use dataspace::testing::Pair; // feature "testing"
use dataspace::transfer::{self, DataAddress};
use dataspace::{Limits, Participant, Secret};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A consumer and a provider in memory; every step is stored as a snapshot.
    let mut pair = Pair::new();
    let consumer = Participant::authenticated(pair.consumer_id().clone());

    // The provider's catalog, answered through its visibility decision.
    let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
    let dataset = Dataset::new(
        "urn:dataset:1".parse()?,
        CatalogOffer::new("urn:offer:1".parse()?).permit(Rule::new("use")),
        Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
    );
    let provider_catalog = Catalog::new("urn:catalog:1".parse()?, pair.provider_id().clone(), dsp).with_dataset(dataset);
    let service = catalog::Service::new(&provider_catalog, &|_: &Participant, _: &Dataset| true);
    let page = service.catalog(&consumer, &catalog::CatalogRequest::new(), Page::all())?;

    // The consumer reads it and asks for the offer.
    let read = Catalog::decode(page.reply().body().as_bytes(), &Limits::default())?;
    let request = read
        .negotiation_request(&read.datasets[0].id, &read.datasets[0].offers[0].id, "https://consumer.example/dsp".parse()?)
        .ok_or("no such offer")?;
    let cpid = pair.consumer_requests(request.offer)?;  // → REQUESTED
    pair.deliver_all()?;

    // The provider agrees to the offer its own catalog holds for this consumer → AGREED.
    let offer = service.offer(&consumer, &"urn:offer:1".parse()?).ok_or("not visible")?;
    let ppid = pair.provider_pid().ok_or("no negotiation")?;
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer, ctx),
        other => panic!("{other:?}"),
    })?;
    pair.deliver_all()?;
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => d.verify(ctx),        // → VERIFIED
        other => panic!("{other:?}"),
    })?;
    pair.deliver_all()?;
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.finalize(ctx),       // → FINALIZED
        other => panic!("{other:?}"),
    })?;
    pair.deliver_all()?;
    assert_eq!(pair.consumer(&cpid)?.state(), negotiation::State::Finalized);

    // A pull transfer under the agreement: the provider starts it with an address and token.
    let tcpid = pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
    pair.deliver_all()?;
    let tppid = pair.provider_transfer_pid().ok_or("no transfer")?;
    let address = DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
        .with_endpoint("https://provider.example/data/1")
        .with_property("authorization", Secret::new("TOKEN"));
    pair.provider_transfer_acts(&tppid, |t, ctx| match t.pending() {
        Some(transfer::Pending::Request(d)) => d.start(Some(address), ctx),  // → STARTED
        other => panic!("{other:?}"),
    })?;
    pair.deliver_all()?;
    let transfer = pair.consumer_transfer(&tcpid)?;
    assert_eq!(transfer.state(), transfer::State::Started);
    assert_eq!(transfer.data_address().and_then(|a| a.property("authorization")).map(Secret::expose), Some("TOKEN"));
    Ok(())
}
```

A real connector does what `Pair` does, over HTTP: decode the body, load the process the
message names, call `receive` with the authenticated sender, store the step, then send its
reply and its message. [The introduction](https://hupe1980.github.io/dataspace/docs/introduction/)
shows that handler whole.

## What you get

- **The whole protocol, both roles.** Catalog, contract negotiation, transfer process (push
  and pull) and the version document, each state machine as one table that the tests cover
  row by row.
- **Sans-I/O.** Every message is one pure step from the stored state to the next. Time and
  random bytes come in through a context; nothing opens a socket or reads a clock.
- **Strict on the wire.** Exactly the 2025-1 JSON-LD context: no repeated keys, no `@graph`,
  no prefixed terms; every message is read once into typed values.
- **Safe by construction.** A process is bound to the participant that started it, and a
  step hands out what to send only after you stored it. A provider agrees only to its own
  terms. A consumer refuses an agreement that grants anything else.
- **Nothing leaks.** One visibility decision answers the catalog, every page and every
  dataset request, and a hidden dataset reads as a missing one. Data-address tokens are
  `Secret`s: redacted in `Debug`, cleared on drop, left out of the redacted snapshot.
- **Unknown is never permit.** `agreement.terms().evaluate("use", &facts)` answers permit,
  deny or unknown, with the place in the policy that decided.
- **Refusals you can act on.** `process.transition: a provider in REQUESTED cannot receive a
  verification message [DSP §8.1.2.1]`, and a reply for the peer that reveals nothing it did
  not send.

## Conformance

[`examples/connector`](examples/connector) is a small connector built on the crate: HTTP,
identity, storage, sending and deciding. CI runs the protocol's official test kit, the
[DSP TCK](https://github.com/eclipse-dataspacetck/dsp-tck) v1.0.3, against it on every push,
with the connector as provider and as consumer. All 65 tests pass.

## Documentation

- [Introduction](https://hupe1980.github.io/dataspace/docs/introduction/): the protocol in one
  page, and what a connector adds around the crate
- Guides: [catalog](https://hupe1980.github.io/dataspace/docs/catalog/),
  [contract negotiation](https://hupe1980.github.io/dataspace/docs/negotiation/),
  [policies](https://hupe1980.github.io/dataspace/docs/policy/),
  [transfer process](https://hupe1980.github.io/dataspace/docs/transfer/),
  [a connector](https://hupe1980.github.io/dataspace/docs/connector/)
- Reference: [refusals](https://hupe1980.github.io/dataspace/docs/refusals/),
  [state machines](https://hupe1980.github.io/dataspace/docs/state-machines/),
  [API](https://docs.rs/dataspace)
- [Changelog](CHANGELOG.md) · [Security policy](SECURITY.md)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
