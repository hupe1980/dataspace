//! What `Message::decode` refuses before any state is touched.

use dataspace::negotiation::Message;
use dataspace::{Code, Limits, Refusal};

const PPID: &str = "urn:uuid:a343fcbf-99fc-4ce8-8e9b-148c97605aab";
const CPID: &str = "urn:uuid:32541fe6-c580-409e-85a8-8a9a32fbe833";

fn decode(body: &str) -> Result<Message, Refusal> {
    Message::decode(body.as_bytes(), &Limits::default())
}

fn verification(context: &str, extra: &str) -> String {
    format!(
        r#"{{"@context":{context},"@type":"ContractAgreementVerificationMessage","providerPid":"{PPID}","consumerPid":"{CPID}"{extra}}}"#
    )
}

const CTX: &str = r#"["https://w3id.org/dspace/2025/1/context.jsonld"]"#;

fn refused(body: &str) -> (Code, Option<String>) {
    let r = decode(body).unwrap_err();
    (r.code(), r.path().map(String::from))
}

#[test]
fn the_context_is_exactly_the_2025_1_context() {
    assert!(decode(&verification(CTX, "")).is_ok());
    assert!(
        decode(&verification(r#""https://w3id.org/dspace/2025/1/context.jsonld""#, "")).is_ok(),
        "a bare string is JSON-LD too"
    );
    for context in [
        r#"["https://w3id.org/dspace/2025/1/context.jsonld","https://evil.example/context.jsonld"]"#,
        r#"[{"providerPid":"@id"},"https://w3id.org/dspace/2025/1/context.jsonld"]"#,
        r#""https://w3id.org/dspace/2024/1/context.json""#,
        "[]",
        "null",
    ] {
        assert_eq!(
            refused(&verification(context, "")),
            (Code::Context, Some("/@context".into())),
            "{context}"
        );
    }
    let missing = format!(
        r#"{{"@type":"ContractAgreementVerificationMessage","providerPid":"{PPID}","consumerPid":"{CPID}"}}"#
    );
    assert_eq!(refused(&missing).0, Code::Context);
}

#[test]
fn the_type_is_a_compact_negotiation_term() {
    for ty in [
        r#""dspace:ContractAgreementVerificationMessage""#,
        r#""CatalogRequestMessage""#,
        "1",
        r#"["ContractAgreementVerificationMessage"]"#,
    ] {
        let body =
            format!(r#"{{"@context":{CTX},"@type":{ty},"providerPid":"{PPID}","consumerPid":"{CPID}"}}"#);
        assert_eq!(refused(&body), (Code::Type, Some("/@type".into())), "{ty}");
    }
}

#[test]
fn keywords_and_prefixed_keys_are_refused_at_any_depth() {
    for (extra, path) in [
        (r#","@graph":[]"#, "/@graph"),
        (r#","@included":[]"#, "/@included"),
        (r#","@reverse":{}"#, "/@reverse"),
        (r#","@nest":{}"#, "/@nest"),
        (r#","dspace:providerPid":"x""#, "/dspace:providerPid"),
        (
            r#","https://w3id.org/dspace/2025/1/providerPid":"x""#,
            "/https:~1~1w3id.org~1dspace~12025~11~1providerPid",
        ),
        (r#","extra":{"@context":"https://evil.example"}"#, "/extra/@context"),
        (r#","extra":[{"odrl:action":"use"}]"#, "/extra/0/odrl:action"),
    ] {
        assert_eq!(refused(&verification(CTX, extra)), (Code::Field, Some(path.into())), "{extra}");
    }
    assert!(
        decode(&verification(CTX, r#","unknown":{"@id":"x","@value":"v","@language":"en"}"#)).is_ok(),
        "plain unknown keys are ignored"
    );
}

#[test]
fn repeated_keys_are_refused() {
    let body = verification(CTX, &format!(r#","providerPid":"{PPID}""#));
    let r = decode(&body).unwrap_err();
    assert_eq!(r.code(), Code::Json);
    assert!(r.detail().contains("providerPid"), "{r}");
}

#[test]
fn the_size_limit_applies_before_parsing() {
    let body = verification(CTX, "");
    let limits = Limits::default().with_max_message_bytes(body.len() - 1);
    let r = Message::decode(body.as_bytes(), &limits).unwrap_err();
    assert_eq!((r.code(), r.status()), (Code::TooLarge, 413));
    assert!(Message::decode(body.as_bytes(), &limits.with_max_message_bytes(body.len())).is_ok());
    assert_eq!(Message::decode(b"[1]", &Limits::default()).unwrap_err().code(), Code::Json);
}

fn request(callback: &str, offer: &str) -> String {
    format!(
        r#"{{"@context":{CTX},"@type":"ContractRequestMessage","consumerPid":"{CPID}"{callback},"offer":{offer}}}"#
    )
}

const OFFER: &str =
    r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{"action":"use"}]}"#;

#[test]
fn a_starting_message_needs_a_valid_callback() {
    assert!(decode(&request(r#","callbackAddress":"https://consumer.example/cb""#, OFFER)).is_ok());
    assert_eq!(refused(&request("", OFFER)), (Code::Field, Some("/callbackAddress".into())));
    for bad in [
        "ftp://c.example",
        "https://user:pw@c.example",
        "https://c.example/?q",
        "https://c.example/#f",
        "c.example",
    ] {
        let r = decode(&request(&format!(r#","callbackAddress":"{bad}""#), OFFER)).unwrap_err();
        assert_eq!((r.code(), r.path()), (Code::CallbackInvalid, Some("/callbackAddress")), "{bad}");
        assert_eq!(r.spec().section(), "8.2.2");
    }
}

#[test]
fn a_request_with_a_provider_pid_continues_a_negotiation() {
    // Both: `providerPid` decides; the callback of a follow-up request is kept but unused.
    let both = format!(
        r#"{{"@context":{CTX},"@type":"ContractRequestMessage","providerPid":"{PPID}","consumerPid":"{CPID}","callbackAddress":"https://c.example","offer":{OFFER}}}"#
    );
    match decode(&both).unwrap() {
        Message::Request(r) => assert_eq!(r.provider_pid.unwrap().as_str(), PPID),
        other => panic!("{other:?}"),
    }
    // Neither: it would start a negotiation without an address to call back.
    assert_eq!(refused(&request("", OFFER)), (Code::Field, Some("/callbackAddress".into())));
}

#[test]
fn offers_follow_the_schema_and_the_prose() {
    let cb = r#","callbackAddress":"https://c.example""#;
    for (offer, path) in [
        (r#"{"@id":"urn:offer:1","target":"urn:dataset:1","permission":[{"action":"use"}]}"#, "/offer/@type"),
        (r#"{"@type":"Offer","target":"urn:dataset:1","permission":[{"action":"use"}]}"#, "/offer/@id"),
        (r#"{"@type":"Offer","@id":"urn:offer:1","permission":[{"action":"use"}]}"#, "/offer/target"),
        (r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1"}"#, "/offer"),
        (
            r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[]}"#,
            "/offer/permission",
        ),
        (
            r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{"action":"use","target":"urn:dataset:2"}]}"#,
            "/offer/permission/0/target",
        ),
        (
            r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{}]}"#,
            "/offer/permission/0/action",
        ),
        (
            r#"{"@type":"Offer","@id":"","target":"urn:dataset:1","permission":[{"action":"use"}]}"#,
            "/offer/@id",
        ),
        (
            r#"{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","profile":7,"permission":[{"action":"use"}]}"#,
            "/offer/profile",
        ),
    ] {
        assert_eq!(refused(&request(cb, offer)), (Code::Field, Some(path.into())), "{offer}");
    }
}

#[test]
fn an_agreement_needs_a_timestamp_with_an_offset() {
    let agreement = |timestamp: &str| {
        format!(
            r#"{{"@context":{CTX},"@type":"ContractAgreementMessage","providerPid":"{PPID}","consumerPid":"{CPID}",
            "agreement":{{"@type":"Agreement","@id":"urn:a:1","target":"urn:dataset:1","assigner":"p","assignee":"c"{timestamp},
            "permission":[{{"action":"use"}}]}}}}"#
        )
    };
    assert!(decode(&agreement(r#","timestamp":"2023-01-01T01:00:00Z""#)).is_ok());
    assert_eq!(refused(&agreement("")), (Code::Field, Some("/agreement/timestamp".into())));
    let r = decode(&agreement(r#","timestamp":"2023-01-01T01:00:00""#)).unwrap_err();
    assert_eq!((r.path(), r.spec().section()), (Some("/agreement/timestamp"), "7.2.3"));
    assert!(r.detail().contains("offset"), "{r}");
}
