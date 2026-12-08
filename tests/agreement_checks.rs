//! Nobody agrees to terms they did not offer: the provider agrees only to its own terms, the
//! consumer refuses an agreement that grants something else or names other parties.
#![cfg(feature = "testing")]

mod common;

use common::{CONSUMER, PROVIDER, offer};
use dataspace::callback::https_only;
use dataspace::negotiation::Message;
use dataspace::negotiation::{Ctx, Inbound, Negotiation, Pending, State, receive};
use dataspace::policy::{Constraint, Operator, Rule};
use dataspace::testing::Pair;
use dataspace::{Code, Limits, Participant, Refusal, Timestamp};
use serde_json::{Value, json};

/// A consumer in REQUESTED that knows the provider's pid, negotiating `common::offer()`.
fn requesting_consumer() -> Negotiation {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    pair.consumer(&cpid).unwrap()
}

/// The agreement message a correct provider would send for `common::offer()`.
fn agreement_message(n: &Negotiation) -> Value {
    json!({
        "@context": ["https://w3id.org/dspace/2025/1/context.jsonld"],
        "@type": "ContractAgreementMessage",
        "providerPid": n.provider_pid().unwrap().as_str(),
        "consumerPid": n.consumer_pid().unwrap().as_str(),
        "agreement": {
            "@type": "Agreement",
            "@id": "urn:uuid:e8dc8655-44c2-46ef-b701-4cffdc2faa44",
            "target": "urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88",
            "assigner": PROVIDER,
            "assignee": CONSUMER,
            "timestamp": "2026-01-01T00:00:00Z",
            "permission": [{
                "action": "use",
                "constraint": [{"leftOperand": "purpose", "operator": "eq", "rightOperand": "research"}]
            }]
        }
    })
}

fn deliver(n: &Negotiation, body: &Value) -> Result<dataspace::negotiation::Step, Refusal> {
    let message = Message::decode(body.to_string().as_bytes(), &Limits::default()).unwrap();
    let provider = Participant::authenticated(PROVIDER.parse().unwrap());
    let local = CONSUMER.parse().unwrap();
    let ctx =
        Ctx { now: Timestamp::from_unix_millis(0), entropy: [5; 32], local: &local, callbacks: &https_only };
    receive(Some(n), Inbound { from: &provider, message }, &ctx)
}

/// Changes the agreement with `edit` and checks the consumer refuses it at `path`.
fn refused_at(edit: impl FnOnce(&mut Value), path: &str) -> Refusal {
    let n = requesting_consumer();
    let mut body = agreement_message(&n);
    edit(&mut body["agreement"]);
    let refusal = deliver(&n, &body).map(|_| ()).unwrap_err();
    assert_eq!((refusal.code(), refusal.path()), (Code::AgreementMismatch, Some(path)), "{refusal}");
    assert_eq!(refusal.spec().section(), "7.2.5");
    assert_eq!(refusal.status(), 400);
    refusal
}

#[test]
fn a_matching_agreement_is_accepted() {
    let n = requesting_consumer();
    let step = deliver(&n, &agreement_message(&n)).unwrap();
    assert_eq!(step.next().state(), State::Agreed);
}

#[test]
fn rule_order_in_the_agreement_does_not_count() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer().permit(Rule::new("read"))).unwrap();
    pair.deliver_all().unwrap();
    let n = pair.consumer(&cpid).unwrap();
    let mut body = agreement_message(&n);
    body["agreement"]["permission"].as_array_mut().unwrap().insert(0, json!({"action": "read"}));
    assert_eq!(deliver(&n, &body).unwrap().next().state(), State::Agreed);
}

#[test]
fn another_target_is_refused() {
    let r = refused_at(|a| a["target"] = json!("urn:dataset:other"), "/agreement/target");
    assert!(r.detail().contains("urn:dataset:other"), "{r}");
}

#[test]
fn another_rule_is_refused() {
    refused_at(
        |a| a["permission"].as_array_mut().unwrap().push(json!({"action": "distribute"})),
        "/agreement/permission",
    );
}

#[test]
fn another_constraint_value_is_refused() {
    let r = refused_at(
        |a| a["permission"][0]["constraint"][0]["rightOperand"] = json!("marketing"),
        "/agreement/permission",
    );
    assert!(r.detail().contains("marketing") && r.detail().contains("research"), "{r}");
}

#[test]
fn another_profile_is_refused() {
    refused_at(|a| a["profile"] = json!("https://profile.example/other"), "/agreement/profile");
}

#[test]
fn another_assigner_is_refused() {
    refused_at(|a| a["assigner"] = json!("did:web:mallory.example"), "/agreement/assigner");
}

#[test]
fn another_assignee_is_refused() {
    refused_at(|a| a["assignee"] = json!("did:web:mallory.example"), "/agreement/assignee");
}

#[test]
fn the_provider_agrees_only_to_its_own_terms() {
    let edited = offer().permit(Rule::new("distribute"));
    let mut pair = Pair::new();
    pair.consumer_requests(edited).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    let refusal = pair
        .provider_acts(&ppid, |n, ctx| match n.pending() {
            Some(Pending::Request(d)) => d.agree(&offer(), ctx),
            other => panic!("{other:?}"),
        })
        .unwrap_err();
    let dataspace::testing::Error::Refused(r) = refusal else { panic!("{refusal:?}") };
    assert_eq!((r.code(), r.path()), (Code::OfferMismatch, Some("/offer/permission")), "{r}");
    assert!(r.detail().contains(r#"{"action":"distribute"}"#), "{r}");
    assert_eq!(pair.provider(&ppid).unwrap().state(), State::Requested);
}

#[test]
fn the_provider_agrees_to_its_terms_in_another_order() {
    let catalogue = offer()
        .permit(Rule::new("read").constrained(Constraint::atomic("spatial", Operator::Eq, "EU")))
        .prohibit(Rule::new("sell"));
    let mut requested = catalogue.clone();
    requested.permission.reverse();
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(requested).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&catalogue, ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap().state(), State::Agreed, "the consumer accepts it too");
}
