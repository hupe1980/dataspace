//! # dataspace
//!
//! The [Eclipse Dataspace Protocol] for Rust, sans-I/O.
//!
//! **This release reserves the name; it contains no API yet.** The first release will
//! implement the protocol's three parts as state machines that take and return
//! messages, so any HTTP stack can carry them:
//!
//! - **Catalog:** catalogue requests and DCAT 3 datasets with their offers.
//! - **Contract negotiation:** the provider's and the consumer's state machines, with
//!   ODRL 2.2 policies as offers and agreements.
//! - **Transfer process:** the states from request to completion, for pull and push.
//!
//! The target is Dataspace Protocol 2025-1, measured with its test kit (the DSP TCK).
//! Every message is checked against the specification when read, and an invalid one is
//! refused with a stable code.
//!
//! [Eclipse Dataspace Protocol]: https://eclipse-dataspace-protocol-base.github.io/DataspaceProtocol/
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]
