//! The version document: built only from 2025-1 HTTPS entries, read selecting only those.

use dataspace::version::{Auth, PATH, ProtocolVersion, VersionDocument};
use dataspace::{Code, Limits, Protocol};

#[test]
fn a_connector_publishes_exactly_what_it_configures() {
    let doc = VersionDocument::new(ProtocolVersion::new("/dsp/2025-1").with_identifier_type("did:web"));
    let body: serde_json::Value = serde_json::from_str(&doc.encode()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"protocolVersions": [
            {"version": "2025-1", "path": "/dsp/2025-1", "binding": "HTTPS", "identifierType": "did:web"}
        ]})
    );
    assert_eq!(PATH, "/.well-known/dspace-version");
}

#[test]
fn a_peer_document_without_2025_1_https_leaves_nothing_to_talk_to() {
    let body = br#"{"protocolVersions":[
        {"version":"2024-1","path":"/dsp","binding":"HTTPS"},
        {"version":"2025-1","path":"/dsp","binding":"MQTT"}]}"#;
    let doc = VersionDocument::decode(body, &Limits::default()).unwrap();
    assert_eq!(doc.entries().len(), 2);
    assert_eq!(doc.supported().count(), 0);
}

#[test]
fn the_specification_example_offers_two_2025_1_endpoints() {
    let body = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/dsp-2025-1/protocol-version.json"
    ))
    .unwrap();
    let doc = VersionDocument::decode(&body, &Limits::default()).unwrap();
    let paths: Vec<_> = doc.supported().map(ProtocolVersion::path).collect();
    assert_eq!(paths, ["/some/path/2025-1", "/different/path/2025-1"]);
    let dcp = doc.supported().find(|e| e.auth().is_some_and(|a| a.protocol() == "DCP")).unwrap();
    assert_eq!(dcp.auth().unwrap().profile(), ["vc11-sl2021/jwt"]);
    assert_eq!(dcp.service_id(), Some("service-qwerty"));
}

#[test]
fn a_path_cannot_leave_the_host() {
    let root = "https://provider.example".parse().unwrap();
    assert_eq!(ProtocolVersion::new("/dsp").base(&root).unwrap().as_str(), "https://provider.example/dsp");
    for path in ["dsp", "//evil.example/dsp", "@evil.example/dsp", ":8443/dsp", "/dsp?x=1", "/dsp#f", ""] {
        assert!(ProtocolVersion::new(path).base(&root).is_none(), "{path}");
    }
}

#[test]
fn a_malformed_document_is_refused_citing_the_versions_clause() {
    for (body, code) in [
        (&b"[]"[..], Code::Json),
        (br#"{"protocolVersions":[],"x":1,"x":2}"#, Code::Json),
        (b"{}", Code::Field),
        (br#"{"protocolVersions":[]}"#, Code::Field),
        (br#"{"protocolVersions":[{"version":"2025-1","binding":"HTTPS"}]}"#, Code::Field),
        (br#"{"protocolVersions":[{"version":"2025-1","path":"/","binding":"HTTPS","auth":{"protocol":"DCP"}}]}"#, Code::Field),
    ] {
        let r = VersionDocument::decode(body, &Limits::default()).unwrap_err();
        assert_eq!((r.code(), r.protocol()), (code, Protocol::Version), "{}", String::from_utf8_lossy(body));
        assert_eq!(r.spec().section(), "4.3");
    }
    let big =
        VersionDocument::decode(&[b' '; 100], &Limits::default().with_max_message_bytes(10)).unwrap_err();
    assert_eq!(big.code(), Code::TooLarge);
}

#[test]
fn auth_round_trips() {
    let doc = VersionDocument::new(ProtocolVersion::new("/a")).with(
        ProtocolVersion::new("/b")
            .with_service_id("urn:s")
            .with_auth(Auth::new("DCP", "1.0").with_profile("vc20-bssl/jwt")),
    );
    assert_eq!(VersionDocument::decode(doc.encode().as_bytes(), &Limits::default()).unwrap(), doc);
}
