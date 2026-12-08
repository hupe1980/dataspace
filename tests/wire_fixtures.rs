//! Every example of the specification, through the decoder of its protocol: decode → encode →
//! decode, and the encoding equals the original document.

use dataspace::catalog::{self, Catalog, Dataset};
use dataspace::version::VersionDocument;
use dataspace::{Code, Limits, Protocol, Refusal, negotiation, transfer};

/// The protocol of an example, by its file name.
fn protocol_of(name: &str) -> Protocol {
    if name.starts_with("transfer-") {
        Protocol::Transfer
    } else if name.starts_with("contract-") {
        Protocol::Negotiation
    } else if name.starts_with("protocol-version") {
        Protocol::Version
    } else {
        Protocol::Catalog
    }
}

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dsp-2025-1");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            out.push((
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&path).unwrap(),
            ));
        }
    }
    out.sort();
    out
}

/// Decodes, re-encodes and compares; `decode` and `encode` are one protocol's.
fn round_trip<M: PartialEq + std::fmt::Debug>(
    name: &str,
    body: &[u8],
    decode: impl Fn(&[u8]) -> Result<M, dataspace::Refusal>,
    encode: impl Fn(&M) -> String,
) {
    let first = decode(body).unwrap_or_else(|r| panic!("{name}: {r}"));
    let encoded = encode(&first);
    let second = decode(encoded.as_bytes()).unwrap_or_else(|r| panic!("{name}: {r}\n{encoded}"));
    assert_eq!(first, second, "{name}");
    assert_eq!(encode(&second), encoded, "{name}: encoding is stable");

    // The encoding is the original document up to key order and the single-valued
    // `profile`, which the crate writes as a string.
    let original: serde_json::Value = serde_json::from_slice(body).unwrap();
    let ours: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(original, ours, "{name}");
}

#[test]
fn every_example_round_trips_by_value() {
    let limits = Limits::default();
    let (mut negotiations, mut transfers, mut catalogs, mut versions) = (0, 0, 0, 0);
    for (name, body) in fixtures() {
        match protocol_of(&name) {
            Protocol::Transfer => {
                round_trip(
                    &name,
                    &body,
                    |b| transfer::Message::decode(b, &limits),
                    transfer::Message::encode,
                );
                transfers += 1;
            }
            Protocol::Negotiation => {
                round_trip(
                    &name,
                    &body,
                    |b| negotiation::Message::decode(b, &limits),
                    negotiation::Message::encode,
                );
                negotiations += 1;
            }
            Protocol::Version => {
                round_trip(&name, &body, |b| VersionDocument::decode(b, &limits), VersionDocument::encode);
                versions += 1;
            }
            _ => {
                match name.as_str() {
                    "catalog.json" | "nested-catalog.json" => {
                        round_trip(&name, &body, |b| Catalog::decode(b, &limits), Catalog::encode);
                    }
                    "dataset.json" => {
                        round_trip(&name, &body, |b| Dataset::decode(b, &limits), Dataset::encode);
                    }
                    _ => round_trip(
                        &name,
                        &body,
                        |b| catalog::Message::decode(b, &limits),
                        catalog::Message::encode,
                    ),
                }
                catalogs += 1;
            }
        }
    }
    assert_eq!((negotiations, transfers, catalogs, versions), (11, 7, 6, 1), "the 2025-1-err2 examples");
}

type Decode<'a> = &'a dyn Fn(&[u8]) -> Result<(), Refusal>;

#[test]
fn each_decoder_refuses_the_other_protocols() {
    let limits = Limits::default();
    let decoders: [(Protocol, Decode<'_>); 3] = [
        (Protocol::Negotiation, &|b| negotiation::Message::decode(b, &limits).map(drop)),
        (Protocol::Transfer, &|b| transfer::Message::decode(b, &limits).map(drop)),
        (Protocol::Catalog, &|b| catalog::Message::decode(b, &limits).map(drop)),
    ];
    for (name, body) in fixtures() {
        let own = protocol_of(&name);
        for (protocol, decode) in &decoders {
            if *protocol == own {
                continue;
            }
            let r = decode(&body).unwrap_err();
            assert_eq!(r.protocol(), *protocol, "{name}");
            let error = format!("\"{}\"", protocol.error_type());
            assert!(r.peer_reply().body().contains(&error), "{name}");
            if own == Protocol::Version {
                assert_eq!(r.code(), Code::Context, "{name}: no @context");
            } else if !(own == Protocol::Catalog && *protocol == Protocol::Catalog) {
                assert_eq!(r.code(), Code::Type, "{name}");
                assert_eq!(r.path(), Some("/@type"), "{name}");
            }
        }
    }
}

#[test]
fn a_transfer_refusal_cites_the_transfer_clauses() {
    let body = br#"{"@context":["https://w3id.org/dspace/2025/1/context.jsonld"],"@type":"TransferStartMessage","providerPid":"urn:p"}"#;
    let r = transfer::Message::decode(body, &Limits::default()).unwrap_err();
    assert_eq!(r.code(), Code::Field);
    assert_eq!(r.spec().section(), "9.2.2");
    assert!(r.peer_reply().body().contains(r#""providerPid":"urn:p""#));
}
