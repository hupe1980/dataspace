+++
title = "Status"
description = "What dataspace implements today, and what the first release brings."
weight = 120
+++

dataspace is **reserved**: version 0.0.1 holds the name and the project setup and has no
API yet.

## Planned for the first release

The target is Dataspace Protocol **2025-1** (Eclipse release 1.0.2, errata 2), measured
with the protocol's test kit, the [DSP TCK](https://github.com/eclipse-dataspacetck/dsp-tck).

| Part of the Dataspace Protocol | Scope |
|---|---|
| Catalog | catalogue requests, DCAT 3 datasets and their offers, under the protocol's JSON-LD context |
| Contract negotiation | the provider's and consumer's state machines (REQUESTED, OFFERED, ACCEPTED, AGREED, VERIFIED, FINALIZED, TERMINATED), ODRL 2.2 offers and agreements |
| Transfer process | REQUESTED, STARTED, SUSPENDED, COMPLETED, TERMINATED, for push and pull |
| Version discovery | the `/.well-known/dspace-version` document |

## Not in scope

An HTTP server or client, authentication of participants, and storage: those stay with
the caller.
