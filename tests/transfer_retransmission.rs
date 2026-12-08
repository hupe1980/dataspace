//! A repeated transfer request is answered, not refused, and never makes a second transfer;
//! once started, the answer comes with the start message again `[DSP §9.2.1]`.
#![cfg(feature = "testing")]

mod common;

use common::{
    AGREEMENT, CPID, consumer_address, finalized, peer_of, provider_address, stored_transfer, with_ctx,
};
use dataspace::Role;
use dataspace::testing::{Delivery, Pair};
use dataspace::transfer::{
    Inbound, Message, MessageKind, Pending, State, Transfer, TransferRequest, receive,
};
use dataspace::{Code, Reason};

fn lose_reply(pair: &mut Pair) {
    let i = pair.in_flight().iter().position(Delivery::is_reply).expect("a reply in flight");
    pair.lose(i).unwrap();
}

fn start(pair: &mut Pair) {
    let ppid = pair.provider_transfer_pid().unwrap();
    pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
        Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
}

#[test]
fn a_request_whose_201_was_lost_is_answered_again() {
    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.deliver(0).unwrap();
    lose_reply(&mut pair);
    let ppid = pair.provider_transfer_pid().unwrap();
    let revision = pair.provider_transfer(&ppid).unwrap().revision();

    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    pair.deliver(0).unwrap();
    let reply = pair.in_flight()[0].clone();
    assert_eq!(reply.status(), Some(201));
    assert!(reply.body().contains(ppid.as_str()) && reply.body().contains("\"state\":\"REQUESTED\""));
    assert_eq!(pair.provider_transfer_pid(), Some(ppid.clone()), "one transfer");
    assert_eq!(pair.provider_transfer(&ppid).unwrap().revision(), revision, "a copy is not stored");
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().provider_pid(), Some(&ppid));
}

#[test]
fn a_request_after_the_start_is_answered_with_the_start_again() {
    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.deliver(0).unwrap();
    lose_reply(&mut pair);
    start(&mut pair);
    pair.drop_in_flight(); // the start is lost too

    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    pair.deliver(0).unwrap();
    let (reply, again) = (pair.in_flight()[0].clone(), pair.in_flight()[1].clone());
    assert_eq!(reply.status(), Some(201));
    assert!(reply.body().contains("\"state\":\"STARTED\""), "{}", reply.body());
    assert!(again.url().unwrap().ends_with("/start"));
    pair.deliver_all().unwrap();
    let consumer = pair.consumer_transfer(&cpid).unwrap();
    assert_eq!(consumer.state(), State::Started);
    assert_eq!(consumer.data_address(), Some(&provider_address()));
}

#[test]
fn a_reused_consumer_pid_with_other_content_is_refused() {
    let t = stored_transfer(Role::Provider, State::Requested);
    let peer = peer_of(Role::Provider);
    let request = |format: &str, agreement: &str, push: bool| {
        Message::Request(TransferRequest {
            id: None,
            consumer_pid: CPID.parse().unwrap(),
            agreement_id: agreement.parse().unwrap(),
            format: format.into(),
            data_address: push.then(consumer_address),
            callback_address: "https://consumer.example/dsp".parse().unwrap(),
        })
    };
    for (case, message) in [
        ("another format", request("HttpData-PUSH", AGREEMENT, false)),
        ("another agreement", request("HttpData-PULL", "urn:agreement:2", false)),
        ("an address", request("HttpData-PULL", AGREEMENT, true)),
    ] {
        let r = with_ctx(Role::Provider, |ctx| {
            receive(Some(&t), Inbound { from: &peer, message, negotiation: None }, ctx)
        })
        .unwrap_err();
        assert_eq!((r.code(), r.status()), (Code::PidReused, 409), "{case}: {r}");
    }
    let same = request("HttpData-PULL", AGREEMENT, false);
    let step = with_ctx(Role::Provider, |ctx| {
        receive(Some(&t), Inbound { from: &peer, message: same, negotiation: None }, ctx)
    })
    .unwrap();
    assert!(!step.changed());
    let committed = step.persisted();
    assert_eq!(committed.reply().unwrap().status(), 201);
    assert!(committed.outbound().is_none(), "nothing started, nothing to send again");
}

/// Sends `sender`'s one message in flight, loses the reply, sends it again: answered 200 with
/// nothing changed.
fn send_twice(pair: &mut Pair, sender: Role, pid: &str, kind: MessageKind) {
    assert_eq!(pair.in_flight().len(), 1, "{}", pair.describe());
    pair.deliver(0).unwrap();
    lose_reply(pair);
    let (cpid, ppid) = (pair.consumer_transfer_pid().unwrap(), pair.provider_transfer_pid().unwrap());
    let revision = match sender.peer() {
        Role::Provider => pair.provider_transfer(&ppid).unwrap().revision(),
        Role::Consumer => pair.consumer_transfer(&cpid).unwrap().revision(),
    };
    pair.retransmit(sender, pid).unwrap();
    pair.deliver(0).unwrap();
    let reply = pair.in_flight()[0].clone();
    assert_eq!(reply.status(), Some(200), "{kind}: {}", reply.body());
    let after = match sender.peer() {
        Role::Provider => pair.provider_transfer(&ppid).unwrap().revision(),
        Role::Consumer => pair.consumer_transfer(&cpid).unwrap().revision(),
    };
    assert_eq!(after, revision, "{kind}: a copy is not stored");
    pair.deliver_all().unwrap();
}

#[test]
fn copies_of_every_other_message_are_acknowledged_unchanged() {
    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_transfer_pid().unwrap();

    start(&mut pair);
    send_twice(&mut pair, Role::Provider, ppid.as_str(), MessageKind::Start);
    pair.consumer_transfer_acts(&cpid, |t, ctx| t.suspend(Reason::new("Pause."), ctx)).unwrap();
    send_twice(&mut pair, Role::Consumer, cpid.as_str(), MessageKind::Suspension);
    pair.consumer_transfer_acts(&cpid, |t, ctx| t.resume(None, ctx)).unwrap();
    send_twice(&mut pair, Role::Consumer, cpid.as_str(), MessageKind::Start);
    pair.provider_transfer_acts(&ppid, Transfer::complete).unwrap();
    send_twice(&mut pair, Role::Provider, ppid.as_str(), MessageKind::Completion);
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().state(), State::Completed);

    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_transfer_pid().unwrap();
    pair.provider_transfer_acts(&ppid, |t, ctx| t.terminate(Reason::new("No."), ctx)).unwrap();
    send_twice(&mut pair, Role::Provider, ppid.as_str(), MessageKind::Termination);
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().state(), State::Terminated);
}
