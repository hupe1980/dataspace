//! # dataspace
//!
//! The [Eclipse Dataspace Protocol] 2025-1 for Rust, sans-I/O: every message is one pure
//! step from the stored state to the next, and the caller carries the bytes.
//!
//! This release implements the **catalog** `[DSP §5]`, the **contract negotiation** `[DSP §7]`
//! and the **transfer process** `[DSP §9]` for both roles, and the **version document**
//! `[DSP §4.3]`: the messages and their wire form, each state machine as one table, one
//! visibility decision behind every catalog answer, decisions that can wait across restarts,
//! refusals that cite the specification, data-address tokens that never reach a log, and
//! versioned snapshots.
//!
//! ```
//! use dataspace::catalog::{self, AccessService, Catalog, DataService, Dataset, Distribution, Page};
//! use dataspace::negotiation::{self, Pending};
//! use dataspace::policy::{CatalogOffer, Rule};
//! use dataspace::testing::Pair;
//! use dataspace::transfer::{self, DataAddress};
//! use dataspace::{Limits, Participant, Secret};
//!
//! // A consumer and a provider in memory; every step is stored as a snapshot.
//! let mut pair = Pair::new();
//! let consumer = Participant::authenticated(pair.consumer_id().clone());
//!
//! // The provider's catalog, answered through its visibility decision.
//! let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
//! let dataset = Dataset::new(
//!     "urn:dataset:1".parse()?,
//!     CatalogOffer::new("urn:offer:1".parse()?).permit(Rule::new("use")),
//!     Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
//! );
//! let provider_catalog = Catalog::new("urn:catalog:1".parse()?, pair.provider_id().clone(), dsp).with_dataset(dataset);
//! let service = catalog::Service::new(&provider_catalog, &|_: &Participant, _: &Dataset| true);
//! let page = service.catalog(&consumer, &catalog::CatalogRequest::new(), Page::all())?;
//!
//! // The consumer reads it and asks for the offer.
//! let read = Catalog::decode(page.reply().body().as_bytes(), &Limits::default())?;
//! let request = read
//!     .negotiation_request(&read.datasets[0].id, &read.datasets[0].offers[0].id, "https://consumer.example/dsp".parse()?)
//!     .ok_or("no such offer")?;
//! let cpid = pair.consumer_requests(request.offer)?;  // → REQUESTED
//! pair.deliver_all()?;
//!
//! // The provider agrees to the offer its own catalog holds for this consumer → AGREED.
//! let offer = service.offer(&consumer, &"urn:offer:1".parse()?).ok_or("not visible")?;
//! let ppid = pair.provider_pid().ok_or("no negotiation")?;
//! pair.provider_acts(&ppid, |n, ctx| match n.pending() {
//!     Some(Pending::Request(d)) => d.agree(&offer, ctx),
//!     other => panic!("{other:?}"),
//! })?;
//! pair.deliver_all()?;
//! pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
//!     Some(Pending::Agreement(d)) => d.verify(ctx),        // → VERIFIED
//!     other => panic!("{other:?}"),
//! })?;
//! pair.deliver_all()?;
//! pair.provider_acts(&ppid, |n, ctx| match n.pending() {
//!     Some(Pending::Verified(d)) => d.finalize(ctx),       // → FINALIZED
//!     other => panic!("{other:?}"),
//! })?;
//! pair.deliver_all()?;
//! assert_eq!(pair.consumer(&cpid)?.state(), negotiation::State::Finalized);
//!
//! // A pull transfer under the agreement: the provider starts it with an address and token.
//! let tcpid = pair.consumer_requests_transfer(&cpid, "HttpData-PULL", None)?;
//! pair.deliver_all()?;
//! let tppid = pair.provider_transfer_pid().ok_or("no transfer")?;
//! let address = DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
//!     .with_endpoint("https://provider.example/data/1")
//!     .with_property("authorization", Secret::new("TOKEN"));
//! pair.provider_transfer_acts(&tppid, |t, ctx| match t.pending() {
//!     Some(transfer::Pending::Request(d)) => d.start(Some(address), ctx),  // → STARTED
//!     other => panic!("{other:?}"),
//! })?;
//! pair.deliver_all()?;
//! let transfer = pair.consumer_transfer(&tcpid)?;
//! assert_eq!(transfer.state(), transfer::State::Started);
//! assert_eq!(transfer.data_address().and_then(|a| a.property("authorization")).map(Secret::expose), Some("TOKEN"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A real connector does what [`testing::Pair`] does: answer catalog requests through a
//! [`catalog::Service`]; decode the body with
//! [`negotiation::Message::decode`] or [`transfer::Message::decode`], load the process the
//! message's `lookup` names, call `receive` with the authenticated sender, store the step's
//! `next()` when it [changed](negotiation::Step::changed) anything (compare-and-swap on the
//! revision), then send the committed step's `reply()` and POST its `outbound()`. The crate
//! never opens a socket, reads a clock or draws a random number: [`Ctx`] carries them in.
//!
//! [Eclipse Dataspace Protocol]: https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/2025-1-err2/
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;

pub mod callback;
pub mod catalog;
pub mod id;
pub mod negotiation;
pub mod participant;
pub mod policy;
mod process;
pub mod refusal;
mod secret;
#[cfg(feature = "testing")]
#[cfg_attr(docsrs, doc(cfg(feature = "testing")))]
pub mod testing;
pub mod time;
pub mod transfer;
pub mod version;
pub mod wire;

pub use callback::CallbackUrl;
pub use negotiation::SnapshotError;
pub use participant::Participant;
pub use process::{Ctx, Reason, Role};
pub use refusal::{Code, Protocol, Refusal, Reply, SpecRef};
pub use secret::Secret;
pub use time::Timestamp;
pub use wire::{Limits, Lookup};

/// The README and the guides on the site, compiled as doctests: an example that stops
/// compiling fails CI.
#[cfg(doctest)]
mod guides {
    #[doc = include_str!("../README.md")]
    struct Readme;
    #[doc = include_str!("../site/content/docs/introduction.md")]
    struct Introduction;
    #[doc = include_str!("../site/content/docs/catalog.md")]
    struct Catalog;
    #[doc = include_str!("../site/content/docs/negotiation.md")]
    struct Negotiation;
    #[doc = include_str!("../site/content/docs/policy.md")]
    struct Policy;
    #[doc = include_str!("../site/content/docs/transfer.md")]
    struct Transfer;
    #[doc = include_str!("../site/content/docs/connector.md")]
    struct Connector;
}
