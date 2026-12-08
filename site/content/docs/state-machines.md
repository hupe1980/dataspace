+++
title = "State machines"
description = "Every transition of the contract negotiation and the transfer process, for each role."
weight = 100
+++

Each table is the crate's own transition table, `negotiation::TABLE` and `transfer::TABLE`,
rendered as it is compiled: a cell is the state after the message, **⇠** when this party receives
it and **⇢** when it sends it. An empty cell is refused — on receipt with `process.transition`
(or `process.direction` when the role never receives that message), and before sending.
`(none)` is the start, when no process exists yet.

<!-- generated: do not edit; BLESS=1 cargo test --test site_pages -->
### Contract negotiation: provider

| State | request | offer | agreement | verification | accepted | finalized | termination |
|---|---|---|---|---|---|---|---|
| (none) | ⇠ REQUESTED | ⇢ OFFERED |  |  |  |  |  |
| REQUESTED |  | ⇢ OFFERED | ⇢ AGREED |  |  |  | ⇠⇢ TERMINATED |
| OFFERED | ⇠ REQUESTED |  |  |  | ⇠ ACCEPTED |  | ⇠⇢ TERMINATED |
| ACCEPTED |  |  | ⇢ AGREED |  |  |  | ⇠⇢ TERMINATED |
| AGREED |  |  |  | ⇠ VERIFIED |  |  | ⇠⇢ TERMINATED |
| VERIFIED |  |  |  |  |  | ⇢ FINALIZED | ⇠⇢ TERMINATED |

### Contract negotiation: consumer

| State | request | offer | agreement | verification | accepted | finalized | termination |
|---|---|---|---|---|---|---|---|
| (none) | ⇢ REQUESTED | ⇠ OFFERED |  |  |  |  |  |
| REQUESTED |  | ⇠ OFFERED | ⇠ AGREED |  |  |  | ⇠⇢ TERMINATED |
| OFFERED | ⇢ REQUESTED |  |  |  | ⇢ ACCEPTED |  | ⇠⇢ TERMINATED |
| ACCEPTED |  |  | ⇠ AGREED |  |  |  | ⇠⇢ TERMINATED |
| AGREED |  |  |  | ⇢ VERIFIED |  |  | ⇠⇢ TERMINATED |
| VERIFIED |  |  |  |  |  | ⇠ FINALIZED | ⇠⇢ TERMINATED |

### Transfer process: provider

| State | request | start | suspension | completion | termination |
|---|---|---|---|---|---|
| (none) | ⇠ REQUESTED |  |  |  |  |
| REQUESTED |  | ⇢ STARTED |  |  | ⇠⇢ TERMINATED |
| STARTED |  |  | ⇠⇢ SUSPENDED | ⇠⇢ COMPLETED | ⇠⇢ TERMINATED |
| SUSPENDED |  | ⇠⇢ STARTED |  |  | ⇠⇢ TERMINATED |

### Transfer process: consumer

| State | request | start | suspension | completion | termination |
|---|---|---|---|---|---|
| (none) | ⇢ REQUESTED |  |  |  |  |
| REQUESTED |  | ⇠ STARTED |  |  | ⇠⇢ TERMINATED |
| STARTED |  |  | ⇠⇢ SUSPENDED | ⇠⇢ COMPLETED | ⇠⇢ TERMINATED |
| SUSPENDED |  | ⇠⇢ STARTED |  |  | ⇠⇢ TERMINATED |
<!-- /generated -->
