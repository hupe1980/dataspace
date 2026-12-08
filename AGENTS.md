# AGENTS.md — dataspace

The Eclipse Dataspace Protocol for Rust, sans-I/O. `README.md` describes the product and
`site/content/docs/` the guides; this file holds the standing rules for an agent.

## Ground rules

- **Breaking changes are fine** until 1.0: hard cuts, a note in `CHANGELOG.md`.
- **Some working directories are gitignored** (design notes, specifications, feedback
  files). Nothing published may point into them.
- **Docs and comments state current truth only.** History goes in `CHANGELOG.md`.
- **Cite the specification** in refusal messages and doc comments as `[DSP §…]`.

## Invariants

- `#![no_std]`, `unsafe_code` forbidden, MSRV 1.85.
- No I/O: the crate never opens a socket, reads a clock or touches a file.

## Build and test

```bash
just ci     # test, lint, deny: the gate
just site   # the documentation site
```
