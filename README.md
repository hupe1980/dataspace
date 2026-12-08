# dataspace

**The Eclipse Dataspace Protocol for Rust, sans-I/O: catalog, contract negotiation and
transfer process as state machines, with DCAT catalogues and ODRL policies.**

[![CI](https://github.com/hupe1980/dataspace/actions/workflows/ci.yml/badge.svg)](https://github.com/hupe1980/dataspace/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)
[![unsafe](https://img.shields.io/badge/unsafe-forbidden-success)](https://github.com/hupe1980/dataspace/blob/main/src/lib.rs)

**[Documentation](https://hupe1980.github.io/dataspace/) · [API reference](https://docs.rs/dataspace)**

> 🚧 **Reserved.** Version 0.0.1 holds the name and the project setup; it has no API yet.

## What it will do

| Part of the protocol | In the first release |
|---|---|
| Catalog | catalogue requests, DCAT 3 datasets and their offers |
| Contract negotiation | the provider's and consumer's state machines (requested, offered, accepted, agreed, verified, finalized, terminated), ODRL 2.2 offers and agreements |
| Transfer process | requested, started, suspended, completed, terminated, for push and pull |

It targets Dataspace Protocol **2025-1** (Eclipse release 1.0.2), checked against the
protocol's own test kit, the [DSP TCK](https://github.com/eclipse-dataspacetck/dsp-tck).
The state machines take and return messages; HTTP, authentication and storage stay with
the caller, so the crate works with any server or client.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
