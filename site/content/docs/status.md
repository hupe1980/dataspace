+++
title = "Status"
description = "Which parts of the Dataspace Protocol 2025-1 dataspace implements, and what stays with the caller."
weight = 120
+++

dataspace implements the **catalog**, the **contract negotiation**, the **transfer process**
and the **version document** of Dataspace Protocol **2025-1** (Eclipse release 1.0.2, errata 2).
CI runs the protocol's test kit, the [DSP TCK](https://github.com/eclipse-dataspacetck/dsp-tck)
v1.0.3, against the [example connector](@/docs/connector.md) in both roles: 65 of 65 tests pass.

| Part of the Dataspace Protocol | Status |
|---|---|
| Contract negotiation | ✅ provider and consumer: all seven messages and both responses, the state machine, decisions, retransmissions, terms comparison and agreement checks, state queries, snapshots, refusals ([guide](@/docs/negotiation.md)) |
| Transfer process | ✅ provider and consumer, push and pull: the five messages and both responses, the state machine, a transfer only under a FINALIZED agreement of the sender, tokens as secrets, repeated requests answered with the start, state queries, snapshots with a redacted form ([guide](@/docs/transfer.md)) |
| Catalog | ✅ provider and consumer: catalog and dataset requests, catalogs, datasets, distributions, data services and their offers with DCAT and Dublin Core metadata, one visibility decision behind every answer, pages with `Link` headers, an offer turned into a negotiation request ([guide](@/docs/catalog.md)) |
| Version discovery | ✅ the `/.well-known/dspace-version` document, written and read, 2025-1 over HTTPS only ([guide](@/docs/catalog.md#versions)) |
| Policies | ✅ every term of the 2025-1 ODRL profile read and compared, duties included; three-valued evaluation — permit, deny, unknown — with an explanation; meaning-changing ODRL outside the profile refused ([guide](@/docs/policy.md)) |
| Catalog filters | not supported: a request with a filter expression is refused |

## Not in scope

An HTTP server or client, authentication of participants, and storage: those stay with
the caller.
