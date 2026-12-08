//! Refusals say what, why, where and which clause; the peer learns only what it sent.
#![cfg(feature = "testing")]

mod common;

use common::{CONSUMER, CPID, PPID, PROVIDER, offer, other_offer, stored};
use dataspace::callback::https_only;
use dataspace::negotiation::Message;
use dataspace::negotiation::{Ctx, Inbound, Pending, Role, State, receive};
use dataspace::{Code, Limits, Participant, Refusal, Timestamp};

const CONTEXT: &str = r#""@context":["https://w3id.org/dspace/2025/1/context.jsonld"]"#;

fn decode(body: &str) -> Result<Message, Refusal> {
    Message::decode(body.as_bytes(), &Limits::default())
}

fn participant(id: &str) -> Participant {
    Participant::authenticated(id.parse().unwrap())
}

fn ctx_run<T>(f: impl FnOnce(&Ctx<'_>) -> T) -> T {
    let local = PROVIDER.parse().unwrap();
    f(&Ctx { now: Timestamp::from_unix_millis(0), entropy: [3; 32], local: &local, callbacks: &https_only })
}

fn deliver(
    state: Option<(Role, State)>,
    from: &str,
    body: &str,
) -> Result<dataspace::negotiation::Step, Refusal> {
    let n = state.map(|(role, state)| stored(role, state));
    let message = decode(body)?;
    ctx_run(|ctx| receive(n.as_ref(), Inbound { from: &participant(from), message }, ctx))
}

fn verification() -> String {
    format!(
        r#"{{{CONTEXT},"@type":"ContractAgreementVerificationMessage","providerPid":"{PPID}","consumerPid":"{CPID}"}}"#
    )
}

fn initial_request(callback: &str) -> String {
    format!(
        r#"{{{CONTEXT},"@type":"ContractRequestMessage","consumerPid":"{CPID}","callbackAddress":"{callback}",
        "offer":{{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{{"action":"use"}}]}}}}"#
    )
}

/// One real refusal for every code.
fn every_code() -> Vec<(Code, Refusal)> {
    let finalized_termination = format!(
        r#"{{{CONTEXT},"@type":"ContractNegotiationTerminationMessage","providerPid":"{PPID}","consumerPid":"{CPID}"}}"#
    );
    let offer_message = format!(
        r#"{{{CONTEXT},"@type":"ContractOfferMessage","providerPid":"{PPID}","consumerPid":"{CPID}",
        "offer":{{"@type":"Offer","@id":"urn:offer:2","target":"urn:dataset:1","permission":[{{"action":"use"}}]}}}}"#
    );
    let mismatch = ctx_run(|ctx| {
        let n = {
            let mut pair = dataspace::testing::Pair::new();
            pair.consumer_requests(offer()).unwrap();
            pair.deliver_all().unwrap();
            pair.provider(&pair.provider_pid().unwrap()).unwrap()
        };
        match n.pending() {
            Some(Pending::Request(d)) => d.agree(&other_offer(), ctx).unwrap_err(),
            other => panic!("{other:?}"),
        }
    });
    let agreement_message = format!(
        r#"{{{CONTEXT},"@type":"ContractAgreementMessage","providerPid":"{PPID}","consumerPid":"{CPID}",
        "agreement":{{"@type":"Agreement","@id":"urn:agreement:1","target":"urn:dataset:other",
        "assigner":"{PROVIDER}","assignee":"{CONSUMER}","timestamp":"2026-01-01T00:00:00Z",
        "permission":[{{"action":"use"}}]}}}}"#
    );
    let refused = |r: Result<_, Refusal>| r.map(|_| ()).unwrap_err();
    vec![
        (
            Code::TooLarge,
            Message::decode(&[b' '; 11], &Limits::default().with_max_message_bytes(10)).unwrap_err(),
        ),
        (Code::Json, decode("{").unwrap_err()),
        (
            Code::Context,
            decode(r#"{"@context":"https://w3id.org/dspace/2024/1/context.json","@type":"x"}"#).unwrap_err(),
        ),
        (Code::Type, decode(&format!(r#"{{{CONTEXT},"@type":"TransferRequestMessage"}}"#)).unwrap_err()),
        (
            Code::Field,
            decode(&format!(
                r#"{{{CONTEXT},"@type":"ContractAgreementVerificationMessage","providerPid":"{PPID}"}}"#
            ))
            .unwrap_err(),
        ),
        (Code::Unknown, refused(deliver(None, CONSUMER, &verification()))),
        (
            Code::NotOwner,
            refused(deliver(
                Some((Role::Provider, State::Agreed)),
                "did:web:mallory.example",
                &verification(),
            )),
        ),
        (
            Code::Direction,
            refused(deliver(Some((Role::Provider, State::Requested)), CONSUMER, &offer_message)),
        ),
        (
            Code::Transition,
            refused(deliver(Some((Role::Provider, State::Requested)), CONSUMER, &verification())),
        ),
        (
            Code::Terminal,
            refused(deliver(Some((Role::Provider, State::Finalized)), CONSUMER, &finalized_termination)),
        ),
        (Code::OfferMismatch, mismatch),
        (
            Code::AgreementMismatch,
            refused(deliver(Some((Role::Consumer, State::Requested)), PROVIDER, &agreement_message)),
        ),
        (Code::CallbackInvalid, decode(&initial_request("ftp://consumer.example")).unwrap_err()),
        (
            Code::CallbackRefused,
            refused(deliver(None, CONSUMER, &initial_request("http://consumer.example"))),
        ),
    ]
}

#[test]
fn every_code_displays_its_clause_and_link() {
    let cases = every_code();
    assert_eq!(cases.len(), 14, "one case per code");
    for (code, refusal) in cases {
        assert_eq!(refusal.code(), code, "{refusal}");
        let text = refusal.to_string();
        assert!(text.starts_with(code.as_str()), "{text}");
        assert!(text.contains(&format!("[DSP §{}]", refusal.spec().section())), "{text}");
        assert!(text.ends_with(&refusal.spec().url()), "{text}");
        assert_eq!(refusal.status(), code.status());
        if let Some(path) = refusal.path() {
            assert!(path.starts_with('/'), "{text}");
            assert!(text.contains(&format!("(at {path})")), "{text}");
        }
    }
}

#[test]
fn field_refusals_point_at_the_field() {
    let cases = [
        (
            format!(r#"{{{CONTEXT},"@type":"ContractAgreementVerificationMessage","providerPid":"{PPID}"}}"#),
            "/consumerPid",
            "7.2.4",
        ),
        (
            format!(
                r#"{{{CONTEXT},"@type":"ContractRequestMessage","consumerPid":"{CPID}","callbackAddress":"https://c.example",
            "offer":{{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{{"action":"use","constraint":[{{"leftOperand":"a","operator":"like","rightOperand":"b"}}]}}]}}}}"#
            ),
            "/offer/permission/0/constraint/0/operator",
            "7.2.1",
        ),
        (
            format!(
                r#"{{{CONTEXT},"@type":"ContractNegotiationEventMessage","providerPid":"{PPID}","consumerPid":"{CPID}","eventType":"PAUSED"}}"#
            ),
            "/eventType",
            "7.2.5",
        ),
    ];
    for (body, path, section) in cases {
        let r = decode(&body).unwrap_err();
        assert_eq!((r.code(), r.path(), r.spec().section()), (Code::Field, Some(path), section), "{r}");
    }
}

#[test]
fn not_owner_is_indistinguishable_from_unknown() {
    let not_owner =
        deliver(Some((Role::Provider, State::Agreed)), "did:web:mallory.example", &verification())
            .unwrap_err();
    let unknown = deliver(None, "did:web:mallory.example", &verification()).unwrap_err();
    assert_eq!(not_owner.code(), Code::NotOwner);
    assert_eq!(unknown.code(), Code::Unknown);
    assert_eq!(not_owner.peer_reply(), unknown.peer_reply(), "byte-identical status and body");
    assert_eq!(not_owner.peer_reply().status(), 404);
    assert!(!not_owner.peer_reply().body().contains("mallory"));
    assert!(not_owner.to_string().contains("mallory"), "the operator sees who it was");
}

#[test]
fn the_peer_reply_repeats_only_what_the_peer_sent() {
    for (_, refusal) in every_code() {
        let body: serde_json::Value = serde_json::from_str(refusal.peer_reply().body()).unwrap();
        assert_eq!(body["@type"], "ContractNegotiationError");
        assert_eq!(body["code"], refusal.code().as_str().replace("not-owner", "unknown"));
        let reason = body["reason"][0].as_str().unwrap();
        assert!(!reason.contains(refusal.detail()), "{reason}");
        if let Some(path) = refusal.path() {
            assert!(!refusal.peer_reply().body().contains(path), "no path for the peer");
        }
        for (key, value) in body.as_object().unwrap() {
            if key.ends_with("Pid") {
                assert!([PPID, CPID].contains(&value.as_str().unwrap()), "{key} was sent by the peer");
            }
        }
    }
}

#[test]
fn an_acknowledgement_fills_in_the_pid_and_nothing_else() {
    let consumer_requested = {
        let mut pair = dataspace::testing::Pair::new();
        let cpid = pair.consumer_requests(offer()).unwrap();
        pair.consumer(&cpid).unwrap()
    };
    let cpid = consumer_requested.consumer_pid().unwrap().as_str().to_owned();
    let ack = |ppid: &str, state: &str| {
        decode(&format!(r#"{{{CONTEXT},"@type":"ContractNegotiation","providerPid":"{ppid}","consumerPid":"{cpid}","state":"{state}"}}"#)).unwrap()
    };
    let from = participant(PROVIDER);
    let step = ctx_run(|ctx| {
        receive(Some(&consumer_requested), Inbound { from: &from, message: ack(PPID, "FINALIZED") }, ctx)
    })
    .unwrap();
    assert_eq!(step.transitions(), []);
    let n = step.next().clone();
    assert_eq!(
        (n.state(), n.provider_pid().unwrap().as_str()),
        (State::Requested, PPID),
        "the state is not the peer's to set"
    );
    let committed = step.persisted();
    assert!(committed.reply().is_none() && committed.outbound().is_none());

    // A second reply naming another provider process is refused: the binding is made once.
    let r = ctx_run(|ctx| {
        receive(Some(&n), Inbound { from: &from, message: ack("urn:uuid:other", "REQUESTED") }, ctx)
    })
    .unwrap_err();
    assert_eq!(r.code(), Code::Unknown);
    // And a reply from another participant is not the provider's.
    let r = ctx_run(|ctx| {
        receive(Some(&n), Inbound { from: &participant(CONSUMER), message: ack(PPID, "REQUESTED") }, ctx)
    })
    .unwrap_err();
    assert_eq!(r.code(), Code::NotOwner);
}

#[test]
fn a_message_for_another_process_of_the_same_peer_is_unknown() {
    let body = format!(
        r#"{{{CONTEXT},"@type":"ContractAgreementVerificationMessage","providerPid":"urn:uuid:not-this-one","consumerPid":"{CPID}"}}"#
    );
    let r = deliver(Some((Role::Provider, State::Agreed)), CONSUMER, &body).unwrap_err();
    assert_eq!(r.code(), Code::Unknown);
}
