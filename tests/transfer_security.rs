//! No transfer outside its agreement, and no token in any debug output or redacted snapshot.

mod common;

use common::{
    AGREEMENT, CONSUMER, CPID, PPID, TOKEN, peer_of, provider_address, stored, stored_transfer, with_ctx,
};
use dataspace::negotiation::{self, Negotiation};
use dataspace::transfer::{
    self, Inbound, Message, Pending, Request, State, Transfer, TransferRequest, TransferStart, receive,
};
use dataspace::{Code, Participant, Reason, Role, SnapshotError};

fn request(agreement: &str) -> Message {
    Message::Request(TransferRequest {
        id: None,
        consumer_pid: CPID.parse().unwrap(),
        agreement_id: agreement.parse().unwrap(),
        format: "HttpData-PULL".into(),
        data_address: None,
        callback_address: "https://consumer.example/dsp".parse().unwrap(),
    })
}

fn provider_receives(
    from: &Participant,
    message: Message,
    n: Option<&Negotiation>,
) -> Result<transfer::Step, dataspace::Refusal> {
    with_ctx(Role::Provider, |ctx| receive(None, Inbound { from, message, negotiation: n }, ctx))
}

#[test]
fn a_request_without_a_usable_agreement_gets_one_answer() {
    let consumer = peer_of(Role::Provider);
    let stranger = Participant::authenticated("did:web:stranger.example".parse().unwrap());
    let finalized = stored(Role::Provider, negotiation::State::Finalized);
    let verified = stored(Role::Provider, negotiation::State::Verified);
    let consumer_held = stored(Role::Consumer, negotiation::State::Finalized);

    let refusals = [
        (
            "another participant's agreement",
            provider_receives(&stranger, request(AGREEMENT), Some(&finalized)),
        ),
        ("an unknown agreement", provider_receives(&consumer, request("urn:agreement:unknown"), None)),
        ("an agreement not finalized", provider_receives(&consumer, request(AGREEMENT), Some(&verified))),
        (
            "a negotiation held as consumer",
            provider_receives(&consumer, request(AGREEMENT), Some(&consumer_held)),
        ),
        (
            "a negotiation with another agreement",
            provider_receives(&consumer, request("urn:agreement:other"), Some(&finalized)),
        ),
    ]
    .map(|(case, result)| (case, result.expect_err(case)));

    let first = refusals[0].1.peer_reply();
    for (case, refusal) in &refusals {
        assert_eq!(refusal.code(), Code::TransferAgreement, "{case}: {refusal}");
        assert_eq!(refusal.spec().section(), "9.2.1", "{case}");
        assert_eq!(refusal.peer_reply(), first, "{case}: the peer cannot tell the cases apart");
    }
    assert_eq!(first.status(), 400);
    assert!(first.body().contains("\"TransferError\"") && first.body().contains("transfer.agreement"));
}

#[test]
fn the_dataset_comes_from_the_agreement() {
    let consumer = peer_of(Role::Provider);
    let finalized = stored(Role::Provider, negotiation::State::Finalized);
    let step = provider_receives(&consumer, request(AGREEMENT), Some(&finalized)).unwrap();
    let t = step.next();
    assert_eq!(t.target(), &finalized.agreement().unwrap().target);
    assert_eq!((t.state(), t.counterparty().as_str()), (State::Requested, CONSUMER));
    assert_eq!(step.persisted().reply().unwrap().status(), 201);
}

#[test]
fn a_consumer_requests_only_from_its_finalized_negotiation() {
    for (role, state) in [
        (Role::Consumer, negotiation::State::Agreed),
        (Role::Consumer, negotiation::State::Verified),
        (Role::Provider, negotiation::State::Finalized),
    ] {
        let n = stored(role, state);
        let r = with_ctx(Role::Consumer, |ctx| {
            transfer::request(
                Request {
                    negotiation: &n,
                    format: "HttpData-PULL".into(),
                    data_address: None,
                    callback: "https://consumer.example/dsp".parse().unwrap(),
                },
                ctx,
            )
        })
        .unwrap_err();
        assert_eq!(r.code(), Code::TransferAgreement, "{role} in {state}");
    }
    let n = stored(Role::Consumer, negotiation::State::Finalized);
    let step = with_ctx(Role::Consumer, |ctx| {
        transfer::request(
            Request {
                negotiation: &n,
                format: "HttpData-PULL".into(),
                data_address: None,
                callback: "https://consumer.example/dsp".parse().unwrap(),
            },
            ctx,
        )
    })
    .unwrap();
    let committed = step.persisted();
    let out = committed.outbound().unwrap();
    assert_eq!(out.url(), "https://provider.example/dsp/transfers/request");
    assert!(out.body().contains(AGREEMENT));
}

/// A started pull transfer as each side holds it, and the steps that got there.
fn started_with_token() -> (Transfer, Transfer, Vec<String>) {
    let mut debug = Vec::new();
    let provider = stored_transfer(Role::Provider, State::Requested);
    let step = with_ctx(Role::Provider, |ctx| match provider.pending() {
        Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    debug.push(format!("{step:?}"));
    let provider = step.next().clone();
    let committed = step.persisted();
    debug.push(format!("{committed:?}"));
    let out = committed.outbound().unwrap().clone();
    debug.push(format!("{out:?}"));
    assert!(out.body().contains(TOKEN), "the encoded message carries the token");

    let consumer = stored_transfer(Role::Consumer, State::Requested);
    let message = Message::decode(out.body().as_bytes(), &dataspace::Limits::default()).unwrap();
    debug.push(format!("{message:?}"));
    let peer = peer_of(Role::Consumer);
    let step = with_ctx(Role::Consumer, |ctx| {
        receive(Some(&consumer), Inbound { from: &peer, message, negotiation: None }, ctx)
    })
    .unwrap();
    debug.push(format!("{step:?}"));
    let consumer = step.next().clone();
    debug.push(format!("{:?}", step.persisted()));
    (provider, consumer, debug)
}

#[test]
fn no_debug_output_shows_a_token() {
    let (provider, consumer, mut debug) = started_with_token();
    debug.push(format!("{provider:?}"));
    debug.push(format!("{consumer:?}"));
    debug.push(format!("{:?}", consumer.data_address().unwrap()));
    debug.push(format!("{:?}", provider.retransmit().unwrap()));
    debug.push(format!(
        "{:?}",
        TransferStart {
            id: None,
            provider_pid: PPID.parse().unwrap(),
            consumer_pid: CPID.parse().unwrap(),
            data_address: Some(provider_address())
        }
    ));
    for text in &debug {
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains("bearer"), "every property value is a secret: {text}");
    }
    assert!(debug.iter().any(|t| t.contains("Secret(..)")), "the properties are there, redacted");
}

#[test]
fn the_redacted_snapshot_holds_no_token_and_does_not_load() {
    let (provider, consumer, _) = started_with_token();
    for t in [&provider, &consumer] {
        let redacted = t.to_snapshot_redacted();
        assert!(!redacted.contains(TOKEN), "{redacted}");
        assert!(redacted.contains("authorization"), "the property names stay: {redacted}");
        assert!(matches!(Transfer::from_snapshot(&redacted), Err(SnapshotError::Invariant(_))));

        let full = t.to_snapshot();
        assert!(full.contains(TOKEN));
        assert_eq!(&Transfer::from_snapshot(&full).unwrap(), t);
    }
}

#[test]
fn a_terminated_transfer_debug_shows_no_token() {
    let (_, consumer, _) = started_with_token();
    let step = with_ctx(Role::Consumer, |ctx| consumer.terminate(Reason::new("Done."), ctx)).unwrap();
    assert!(!format!("{step:?}").contains(TOKEN));
}
