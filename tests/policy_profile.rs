//! Every ODRL term of the 2025-1 context is read and compared — a permission's duty included —
//! and the ODRL properties outside it that would change a policy are refused.
#![cfg(feature = "testing")]

mod common;

use common::{CONSUMER, PROVIDER};
use dataspace::callback::https_only;
use dataspace::negotiation::{Ctx, Inbound, Message, Negotiation, receive};
use dataspace::policy::{MessageOffer, Rule};
use dataspace::testing::Pair;
use dataspace::{Code, Limits, Participant, Refusal, Timestamp};
use serde_json::{Value, json};

const TARGET: &str = "urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88";

fn offer_with_duty() -> MessageOffer {
    MessageOffer::new("urn:offer:duty".parse().unwrap(), TARGET.parse().unwrap())
        .permit(Rule::new("use").with_duty(Rule::new("delete")))
}

fn request(offer: &Value) -> Value {
    json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "ContractRequestMessage",
        "consumerPid": "urn:uuid:32541fe6-c580-409e-85a8-8a9a32fbe833",
        "callbackAddress": "https://consumer.example/dsp",
        "offer": offer
    })
}

fn decode(body: &Value) -> Result<Message, Refusal> {
    Message::decode(body.to_string().as_bytes(), &Limits::default())
}

#[test]
fn a_duty_survives_decode_and_encode() {
    let offer = json!({"@type": "Offer", "@id": "urn:o", "target": TARGET, "permission": [{
        "action": "use",
        "duty": [{"action": "delete", "constraint": [{"leftOperand": "dateTime", "operator": "lteq",
            "rightOperand": {"@value": "2027-01-01T00:00:00Z", "@type": "xsd:dateTime"}}]}]
    }]});
    let message = decode(&request(&offer)).unwrap();
    let encoded: Value = serde_json::from_str(&message.encode()).unwrap();
    assert_eq!(encoded["offer"], offer);
}

#[test]
fn meaning_changing_odrl_outside_the_context_is_refused_by_name() {
    let rule = |extra: Value| {
        let mut r = json!({"action": "use", "constraint": [{"leftOperand": "count", "operator": "lteq", "rightOperand": "5"}]});
        r.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        r
    };
    let cases = [
        (json!({"inheritFrom": "urn:parent", "permission": [rule(json!({}))]}), "/offer/inheritFrom"),
        (json!({"conflict": "perm", "permission": [rule(json!({}))]}), "/offer/conflict"),
        (json!({"permission": [rule(json!({"remedy": [{"action": "pay"}]}))]}), "/offer/permission/0/remedy"),
        (json!({"permission": [rule(json!({"refinement": []}))]}), "/offer/permission/0/refinement"),
        (
            json!({"obligation": [rule(json!({"consequence": [{"action": "pay"}]}))], "permission": [rule(json!({}))]}),
            "/offer/obligation/0/consequence",
        ),
        (
            json!({"permission": [{"action": "use", "constraint": [{"leftOperand": "elapsedTime", "operator": "lteq", "rightOperand": "30", "unit": "days"}]}]}),
            "/offer/permission/0/constraint/0/unit",
        ),
        (
            json!({"permission": [{"action": "use", "constraint": [{"leftOperand": "count", "operator": "lteq", "rightOperand": "5", "dataType": "xsd:integer"}]}]}),
            "/offer/permission/0/constraint/0/dataType",
        ),
        (
            json!({"permission": [{"action": "use", "constraint": [{"leftOperand": "count", "operator": "lteq", "rightOperand": "5", "status": "3"}]}]}),
            "/offer/permission/0/constraint/0/status",
        ),
        (
            json!({"permission": [{"action": "use", "constraint": [{"leftOperand": "count", "operator": "lteq", "rightOperandReference": "urn:x"}]}]}),
            "/offer/permission/0/constraint/0/rightOperandReference",
        ),
        (
            json!({"permission": [rule(json!({"assignee": "did:web:someone.example"}))]}),
            "/offer/permission/0/assignee",
        ),
        (
            json!({"permission": [rule(json!({"assigner": "did:web:someone.example"}))]}),
            "/offer/permission/0/assigner",
        ),
        (
            json!({"permission": [rule(json!({}))], "prohibition": [{"action": "distribute", "duty": [{"action": "pay"}]}]}),
            "/offer/prohibition/0/duty",
        ),
        (
            json!({"permission": [{"action": "use", "duty": [{"action": "pay", "duty": [{"action": "log"}]}]}]}),
            "/offer/permission/0/duty/0/duty",
        ),
    ];
    for (body, path) in cases {
        let mut offer = json!({"@type": "Offer", "@id": "urn:o", "target": TARGET});
        offer.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
        let refusal = decode(&request(&offer)).unwrap_err();
        assert_eq!((refusal.code(), refusal.path()), (Code::Field, Some(path)), "{refusal}");
        let key = path.rsplit('/').next().unwrap();
        assert!(refusal.detail().contains(key), "{refusal}");
    }
}

/// A consumer in REQUESTED negotiating [`offer_with_duty`], and the agreement a correct provider
/// sends for it.
fn negotiating() -> (Negotiation, Value) {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer_with_duty()).unwrap();
    pair.deliver_all().unwrap();
    let n = pair.consumer(&cpid).unwrap();
    let message = json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "ContractAgreementMessage",
        "providerPid": n.provider_pid().unwrap().as_str(),
        "consumerPid": n.consumer_pid().unwrap().as_str(),
        "agreement": {
            "@type": "Agreement", "@id": "urn:agreement:1", "target": TARGET,
            "assigner": PROVIDER, "assignee": CONSUMER, "timestamp": "2026-01-01T00:00:00Z",
            "permission": [{"action": "use", "duty": [{"action": "delete"}]}]
        }
    });
    (n, message)
}

fn deliver(n: &Negotiation, body: &Value) -> Result<(), Refusal> {
    let provider = Participant::authenticated(PROVIDER.parse().unwrap());
    let local = CONSUMER.parse().unwrap();
    let ctx =
        Ctx { now: Timestamp::from_unix_millis(0), entropy: [5; 32], local: &local, callbacks: &https_only };
    receive(Some(n), Inbound { from: &provider, message: decode(body)? }, &ctx).map(drop)
}

#[test]
fn an_agreement_with_the_offers_duty_is_accepted() {
    let (n, message) = negotiating();
    deliver(&n, &message).unwrap();
}

#[test]
fn an_agreement_that_drops_adds_or_changes_a_duty_is_refused() {
    let edits: [fn(&mut Value); 3] = [
        |p| drop(p.as_object_mut().unwrap().remove("duty")),
        |p| p["duty"].as_array_mut().unwrap().push(json!({"action": "pay"})),
        |p| p["duty"][0]["action"] = json!("archive"),
    ];
    for edit in edits {
        let (n, mut message) = negotiating();
        edit(&mut message["agreement"]["permission"][0]);
        let refusal = deliver(&n, &message).unwrap_err();
        assert_eq!(refusal.code(), Code::AgreementMismatch, "{refusal}");
        assert!(refusal.detail().contains("duty"), "{refusal}");
    }
}
