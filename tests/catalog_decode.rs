//! Reading catalogs: metadata kept, aliasing and misplaced policies refused, the required
//! parts of a dataset enforced.

use dataspace::catalog::{AccessService, Catalog, Dataset, Message, Metadata};
use dataspace::{Code, Limits, Protocol};

const CTX: &str = r#""@context":["https://w3id.org/dspace/2025/1/context.jsonld"]"#;

fn catalog(dataset: &str, extra: &str) -> String {
    format!(
        r#"{{{CTX},"@id":"urn:c","@type":"Catalog","participantId":"did:web:p.example"{extra},
        "service":[{{"@id":"urn:s","@type":"DataService","endpointURL":"https://p.example/dsp"}}],
        "dataset":[{dataset}]}}"#
    )
}

const OFFER: &str = r#"{"@id":"urn:o","@type":"Offer","permission":[{"action":"use"}]}"#;
const DIST: &str = r#"{"@type":"Distribution","format":"HttpData-PULL","accessService":"urn:s"}"#;

fn dataset(extra: &str) -> String {
    format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[{OFFER}],"distribution":[{DIST}]{extra}}}"#)
}

fn refused(body: &str) -> dataspace::Refusal {
    let r = Catalog::decode(body.as_bytes(), &Limits::default()).unwrap_err();
    assert_eq!(r.protocol(), Protocol::Catalog);
    assert!(r.peer_reply().body().contains(r#""@type":"CatalogError""#));
    r
}

#[test]
fn metadata_is_kept_through_decode_and_encode() {
    let body = catalog(
        &dataset(
            r#","dct:title":"Weather","dcat:keyword":["weather","hourly"],"dct:description":{"@value":"Hourly.","@language":"en"}"#,
        ),
        r#","dct:publisher":"Provider Inc.""#,
    );
    let c = Catalog::decode(body.as_bytes(), &Limits::default()).unwrap();
    let d = &c.datasets[0];
    assert_eq!(d.metadata.text("dct:title"), Some("Weather"));
    assert_eq!(d.metadata.text("dct:description"), Some("Hourly."));
    assert_eq!(d.metadata.json("dcat:keyword").as_deref(), Some(r#"["weather","hourly"]"#));
    assert_eq!(c.metadata.text("dct:publisher"), Some("Provider Inc."));
    assert_eq!(Catalog::decode(c.encode().as_bytes(), &Limits::default()).unwrap(), c);
}

#[test]
fn a_prefixed_protocol_term_or_foreign_namespace_is_refused_by_name() {
    for (key, value) in [
        ("dcat:dataset", "[]"),
        ("dcat:distribution", "[]"),
        ("dct:format", r#""x""#),
        ("odrl:hasPolicy", "[]"),
        ("dspace:participantId", r#""did:web:x.example""#),
        ("http://purl.org/dc/terms/title", r#""x""#),
        ("@graph", "[]"),
    ] {
        let r = refused(&catalog(&dataset(&format!(r#","{key}":{value}"#)), ""));
        assert_eq!(r.code(), Code::Field, "{key}");
        assert!(r.detail().contains(key), "{key}: {}", r.detail());
        assert_eq!(r.path(), Some(format!("/dataset/0/{}", key.replace('/', "~1")).as_str()), "{key}");
    }
}

#[test]
fn an_offer_in_a_catalog_has_no_target() {
    let offer = r#"{"@id":"urn:o","@type":"Offer","target":"urn:other","permission":[{"action":"use"}]}"#;
    let body = catalog(
        &format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[{offer}],"distribution":[{DIST}]}}"#),
        "",
    );
    let r = refused(&body);
    assert_eq!(r.path(), Some("/dataset/0/hasPolicy/0/target"));
    assert_eq!(r.spec().section(), "5.3.2");
}

#[test]
fn a_dataset_needs_an_offer_and_a_distribution() {
    for (ds, key) in [
        (format!(r#"{{"@id":"urn:d","@type":"Dataset","distribution":[{DIST}]}}"#), "hasPolicy"),
        (
            format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[],"distribution":[{DIST}]}}"#),
            "hasPolicy",
        ),
        (format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[{OFFER}]}}"#), "distribution"),
    ] {
        let r = refused(&catalog(&ds, ""));
        assert_eq!(r.path(), Some(format!("/dataset/0/{key}").as_str()), "{ds}");
    }
}

#[test]
fn a_distribution_needs_a_format_and_an_access_service() {
    for (dist, path) in [
        (r#"{"@type":"Distribution","accessService":"urn:s"}"#, "/format"),
        (r#"{"@type":"Distribution","format":"","accessService":"urn:s"}"#, "/format"),
        (r#"{"@type":"Distribution","format":"F"}"#, "/accessService"),
        (
            r#"{"@type":"Distribution","format":"F","accessService":{"@id":"urn:s","@type":"DataService"}}"#,
            "/accessService/endpointURL",
        ),
    ] {
        let ds =
            format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[{OFFER}],"distribution":[{dist}]}}"#);
        let r = refused(&catalog(&ds, ""));
        assert_eq!(r.path(), Some(format!("/dataset/0/distribution/0{path}").as_str()), "{dist}");
    }
}

#[test]
fn a_catalog_carries_no_policy_and_the_root_names_its_provider() {
    let r = refused(&catalog(&dataset(""), &format!(r#","hasPolicy":[{OFFER}]"#)));
    assert_eq!(r.path(), Some("/hasPolicy"));
    let r = refused(
        &catalog(&dataset(""), "").replace(r#""participantId":"did:web:p.example""#, r#""title":"x""#),
    );
    assert_eq!(r.path(), Some("/participantId"));
}

#[test]
fn an_inline_access_service_resolves_to_its_endpoint() {
    let dist = r#"{"@type":"Distribution","format":"F","accessService":{"@id":"urn:x","@type":"DataService","endpointURL":"https://elsewhere.example/dsp"}}"#;
    let ds = format!(r#"{{"@id":"urn:d","@type":"Dataset","hasPolicy":[{OFFER}],"distribution":[{dist}]}}"#);
    let c = Catalog::decode(catalog(&ds, "").as_bytes(), &Limits::default()).unwrap();
    let d = &c.datasets[0].distributions[0];
    assert!(matches!(d.access_service, AccessService::Inline(_)));
    assert_eq!(c.endpoint(d).unwrap().as_str(), "https://elsewhere.example/dsp");
}

#[test]
fn a_dataset_document_is_not_a_catalog_and_back() {
    let ds = format!("{{{CTX},{}", &dataset("")[1..]);
    assert!(Dataset::decode(ds.as_bytes(), &Limits::default()).is_ok());
    assert_eq!(Catalog::decode(ds.as_bytes(), &Limits::default()).unwrap_err().code(), Code::Type);
    assert_eq!(
        Dataset::decode(catalog(&dataset(""), "").as_bytes(), &Limits::default()).unwrap_err().code(),
        Code::Type
    );
    assert_eq!(Message::decode(ds.as_bytes(), &Limits::default()).unwrap_err().code(), Code::Type);
}

#[test]
fn metadata_takes_only_metadata_keys() {
    let mut m = Metadata::default();
    m.insert_text("dct:title", "T").unwrap();
    for key in ["title", "dcat:dataset", "dct:format", "odrl:x", "dct:", "dct:a b"] {
        assert_eq!(m.insert_text(key, "x").unwrap_err().code(), Code::Field, "{key}");
    }
    assert_eq!(m.insert_json("dct:title", "{").unwrap_err().code(), Code::Json);
    assert_eq!(m.insert_json("dct:title", r#"{"@graph":[]}"#).unwrap_err().code(), Code::Field);
    assert_eq!(m.insert_json("dct:title", r#"{"a":1,"a":2}"#).unwrap_err().code(), Code::Json);
    assert_eq!(m.keys().collect::<Vec<_>>(), ["dct:title"]);
}
