# A Dataspace Protocol connector on `dataspace`

The `dataspace` crate decides; this program does everything around it. It has an HTTP server
(tiny_http), an HTTP client (ureq), bearer-token authentication, an in-memory store with
compare-and-swap, sending with retries, and a `Policy` that takes the decisions a party owes.
The DSP TCK runs against it in CI, in both roles, and all 65 tests pass.

```bash
just connector    # localhost:8080, protocol at http://localhost:8080/dsp
just tck          # the DSP TCK v1.0.3 against it, in Docker (testcontainers)
cargo test        # unit tests, and two connectors negotiating over HTTP
```

| File | What it holds |
|---|---|
| [`src/connector.rs`](src/connector.rs) | routes, authentication, the stores, sending, the management API, the `Policy` trait and the `Trade` policy |
| [`src/tck.rs`](src/tck.rs) | what the TCK expects: its datasets, its agreements, a script per test |
| [`src/main.rs`](src/main.rs) | configuration from `DSP_*` variables, the catalog, the server threads |
| [`tests/tck.rs`](tests/tck.rs) | the TCK image, pinned by digest, against the connector |
| [`tck.properties`](tck.properties) | the TCK's configuration |

The [connector guide](https://hupe1980.github.io/dataspace/docs/connector/) walks through it:
how to run two of them against each other, the configuration, and what each part does.

It is an example, not a product: state lives in memory, and a shared token per peer stands
in for a dataspace identity layer.
