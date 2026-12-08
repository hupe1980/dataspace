# Changelog

## 0.1.0 (2026-12-08)

The first release: the catalog, the contract negotiation, the transfer process and the version
document of Dataspace Protocol 2025-1, for both roles. The DSP TCK v1.0.3 passes in full
(65 of 65 tests, provider and consumer) against `examples/connector`.

### Contract negotiation

- `negotiation::receive`, `request`, `offer` and `Negotiation::terminate`: one pure step each.
  A `Step` hands out its reply and outbound message only through `Step::persisted`;
  `Step::changed` says whether there is anything to store.
- `Negotiation::pending`: the decisions a party owes, as consuming handles. `RequestDecision::agree`
  agrees only to the provider's own offer; `Pending::Verified` lets a provider finalize or
  terminate after the consumer's verification.
- Retransmissions: a copy of the last message received, with the same `@id` and content, is
  answered as the original was, without a second negotiation or a store write.
- A consumer refuses an agreement whose target, terms or parties differ from the negotiation
  (`negotiation.agreement-mismatch`). `policy::Terms::diff` compares policies by meaning.
- `negotiation::query` for `GET /negotiations/:pid`; `negotiation::TABLE` lists every allowed
  transition.

### Transfer process

- `transfer::receive`, `request`, `StartDecision::start`, `Transfer::suspend`, `resume`,
  `complete` and `terminate`: push and pull, from `transfer::TABLE`.
- A provider accepts a request only under its own FINALIZED agreement with the sender; every
  other case gets one answer (`transfer.agreement`). A repeated request is answered with the
  start again.
- `Secret` and `transfer::DataAddress`: tokens redacted in `Debug`, zeroized on drop, left out
  of `Transfer::to_snapshot_redacted`. `transfer::query` for `GET /transfers/:pid`.

### Catalog and version document

- `catalog::Catalog`, `Dataset`, `Distribution`, `DataService` with builders, `decode` and
  `encode`; Dublin Core and DCAT metadata in `catalog::Metadata`.
- `catalog::Service`: the catalog, every page, every dataset and every offer through one
  visibility decision; a hidden dataset reads as a missing one. `Page` and `CatalogPage::link`
  for paging with `Link` headers.
- `Catalog::negotiation_request`: from a decoded catalog to a negotiation request.
- `version::VersionDocument`: `/.well-known/dspace-version`, written and read.

### Policies

- ODRL 2.2 offers, agreements, rules, constraints and duties, as the 2025-1 profile defines them;
  meaning-changing ODRL outside the profile is refused.
- `Terms::evaluate(action, &Facts) -> Verdict`: permit with its duties, deny or unknown, with the
  place in the policy that decided. Unknown is never permit.

### Wire, refusals and snapshots

- Messages and responses in compact JSON-LD: exactly the 2025-1 context, no repeated keys, no
  meaning-changing JSON-LD keywords, no prefixed terms. Every message keeps its `@id`.
- `Refusal`: a stable `Code`, the clause it cites, the field, the HTTP status, and an error body
  for the peer that reveals nothing it did not send. `Code::ALL` lists every code.
- `to_snapshot` / `from_snapshot`: versioned JSON with a revision for compare-and-swap.
- `testing::Pair` (feature `testing`): a consumer and a provider in memory, with controllable
  delivery order and loss.
- `no_std` with `alloc`, `unsafe` forbidden, MSRV 1.85. Dependencies: `serde`, `serde_json`,
  `zeroize`.

## 0.0.1 (2026-12-08)

Reserved the name.
