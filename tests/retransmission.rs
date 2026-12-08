//! A message sent again after its reply was lost is answered again, not refused, and costs
//! the receiver no second negotiation and no store write.
#![cfg(feature = "testing")]

mod common;

use common::{CONSUMER, offer, other_offer};
use dataspace::callback::https_only;
use dataspace::negotiation::Message;
use dataspace::negotiation::{Ctx, Inbound, Pending, Reason, Role, State, receive};
use dataspace::testing::{Error, Pair};
use dataspace::{Code, Limits, Participant, Timestamp};

fn pids(pair: &Pair) -> (String, String) {
    let ppid = pair.provider_pid().expect("exactly one provider negotiation");
    let cpid = pair.consumer_pid().expect("exactly one consumer negotiation");
    (ppid.as_str().into(), cpid.as_str().into())
}

fn revision(pair: &Pair, role: Role) -> u64 {
    match role {
        Role::Provider => pair.provider(&pair.provider_pid().unwrap()).unwrap().revision(),
        Role::Consumer => pair.consumer(&pair.consumer_pid().unwrap()).unwrap().revision(),
    }
}

fn lose_reply(pair: &mut Pair) {
    let i =
        pair.in_flight().iter().position(dataspace::testing::Delivery::is_reply).expect("a reply in flight");
    pair.lose(i).unwrap();
}

/// Delivers `sender`'s one message in flight, loses the reply, sends the message again and
/// checks that the receiver answers `status` without changing anything.
fn send_twice(pair: &mut Pair, sender: Role, status: u16) {
    assert_eq!(pair.in_flight().len(), 1, "{}", pair.describe());
    pair.deliver(0).unwrap();
    lose_reply(pair);
    let (ppid, cpid) = pids(pair);
    let receiver = sender.peer();
    let before = revision(pair, receiver);
    let state = match receiver {
        Role::Provider => pair.provider(&pair.provider_pid().unwrap()).unwrap().state(),
        Role::Consumer => pair.consumer(&pair.consumer_pid().unwrap()).unwrap().state(),
    };
    let pid = if sender == Role::Provider { ppid } else { cpid };
    pair.retransmit(sender, &pid).unwrap();
    let copy = pair.in_flight().len() - 1;
    pair.deliver(copy).unwrap();
    let reply = pair.in_flight().last().unwrap().clone();
    assert_eq!(reply.status(), Some(status), "{}", reply.body());
    assert!(reply.body().contains(&format!(r#""state":"{state}""#)), "{}", reply.body());
    assert_eq!(revision(pair, receiver), before, "a copy is not stored");
    pids(pair); // still exactly one negotiation on each side
    pair.deliver_all().unwrap();
}

#[test]
fn initial_request_copy_is_answered_201() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver(0).unwrap();
    pair.lose(0).unwrap(); // the 201
    assert!(pair.consumer(&cpid).unwrap().provider_pid().is_none());

    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    pair.deliver(0).unwrap();
    let reply = &pair.in_flight()[0];
    assert_eq!(reply.status(), Some(201));
    assert!(reply.body().contains(r#""state":"REQUESTED""#));
    let ppid = pair.provider_pid().expect("still one provider negotiation");
    assert_eq!(pair.provider(&ppid).unwrap().revision(), 1);

    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap().provider_pid(), Some(&ppid), "learned from the second 201");
}

#[test]
fn initial_offer_copy_is_answered_201() {
    let mut pair = Pair::new();
    let ppid = pair.provider_offers(offer()).unwrap();
    pair.deliver(0).unwrap();
    pair.lose(0).unwrap();
    pair.retransmit(Role::Provider, ppid.as_str()).unwrap();
    pair.deliver(0).unwrap();
    assert_eq!(pair.in_flight()[0].status(), Some(201));
    let cpid = pair.consumer_pid().expect("still one consumer negotiation");
    assert_eq!(pair.consumer(&cpid).unwrap().revision(), 1);
    pair.deliver_all().unwrap();
    assert_eq!(pair.provider(&ppid).unwrap().consumer_pid(), Some(&cpid));
}

#[test]
fn every_kind_is_acknowledged_again() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    send_twice(&mut pair, Role::Consumer, 201); // request (starting)
    let ppid = pair.provider_pid().unwrap();

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(other_offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Provider, 200); // offer

    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Offer(d)) => d.counter(offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Consumer, 200); // request (follow-up)

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(other_offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Offer(d)) => d.accept(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Consumer, 200); // accepted

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Accepted(d)) => d.agree(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Provider, 200); // agreement

    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => d.verify(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Consumer, 200); // verification

    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.finalize(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    send_twice(&mut pair, Role::Provider, 200); // finalized
    assert_eq!(pair.consumer(&cpid).unwrap().state(), State::Finalized);
}

#[test]
fn a_termination_copy_is_acknowledged() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    pair.consumer_acts(&cpid, |n, ctx| n.terminate(Reason::new("changed my mind"), ctx)).unwrap();
    send_twice(&mut pair, Role::Consumer, 200);
    assert_eq!(pair.provider(&pair.provider_pid().unwrap()).unwrap().state(), State::Terminated);
}

#[test]
fn a_known_acknowledgement_changes_nothing() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let before = pair.consumer(&cpid).unwrap().revision();
    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    pair.deliver_all().unwrap(); // a second 201, naming the providerPid the consumer knows
    assert_eq!(pair.consumer(&cpid).unwrap().revision(), before);
}

#[test]
fn other_content_is_not_a_copy() {
    let mut pair = Pair::new();
    let ppid = pair.provider_offers(offer()).unwrap();
    pair.deliver_all().unwrap();
    let cpid = pair.consumer_pid().unwrap();
    let consumer = pair.consumer(&cpid).unwrap();
    // The same kind as the last message received, with other terms: it goes through the
    // table, which has no row for an offer in OFFERED.
    let body = format!(
        r#"{{"@context":["https://w3id.org/dspace/2025/1/context.jsonld"],"@type":"ContractOfferMessage",
        "providerPid":"{ppid}","consumerPid":"{cpid}","offer":{{"@type":"Offer","@id":"urn:offer:9",
        "target":"urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88","permission":[{{"action":"read"}}]}}}}"#
    );
    let message = Message::decode(body.as_bytes(), &Limits::default()).unwrap();
    let provider = Participant::authenticated(pair.provider_id().clone());
    let local = pair.consumer_id().clone();
    let ctx =
        Ctx { now: Timestamp::from_unix_millis(0), entropy: [7; 32], local: &local, callbacks: &https_only };
    let refusal = receive(Some(&consumer), Inbound { from: &provider, message }, &ctx).unwrap_err();
    assert_eq!(refusal.code(), Code::Transition, "{refusal}");
}

#[test]
fn a_copy_after_sending_goes_through_the_table() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(other_offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Offer(d)) => d.counter(offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap(); // provider REQUESTED by the follow-up request
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(other_offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.drop_in_flight(); // the provider's second offer is lost
    // The provider has sent since the follow-up request arrived: the same request again is
    // a new request, which the table takes in OFFERED.
    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    pair.deliver(0).unwrap();
    assert_eq!(pair.in_flight()[0].status(), Some(200));
    let provider = pair.provider(&ppid).unwrap();
    assert_eq!((provider.state(), provider.offer()), (State::Requested, &offer()));
}

#[test]
fn a_reused_process_id_with_other_terms_is_refused() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver(0).unwrap();
    pair.lose(0).unwrap();
    let provider = pair.provider(&pair.provider_pid().unwrap()).unwrap();
    let body = format!(
        r#"{{"@context":["https://w3id.org/dspace/2025/1/context.jsonld"],"@type":"ContractRequestMessage",
        "consumerPid":"{cpid}","callbackAddress":"https://consumer.example/dsp","offer":{{"@type":"Offer",
        "@id":"urn:offer:9","target":"urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88",
        "permission":[{{"action":"read"}}]}}}}"#
    );
    let message = Message::decode(body.as_bytes(), &Limits::default()).unwrap();
    let consumer = Participant::authenticated(CONSUMER.parse().unwrap());
    let local = pair.provider_id().clone();
    let ctx =
        Ctx { now: Timestamp::from_unix_millis(0), entropy: [7; 32], local: &local, callbacks: &https_only };
    let refusal = receive(Some(&provider), Inbound { from: &consumer, message }, &ctx).unwrap_err();
    assert_eq!((refusal.code(), refusal.path()), (Code::PidReused, Some("/offer")), "{refusal}");

    let mallory = Participant::authenticated("did:web:mallory.example".parse().unwrap());
    let message = Message::decode(body.as_bytes(), &Limits::default()).unwrap();
    let refusal = receive(Some(&provider), Inbound { from: &mallory, message }, &ctx).unwrap_err();
    assert_eq!(refusal.code(), Code::NotOwner);
}

#[test]
fn a_late_copy_of_the_initial_request_is_refused_once_the_provider_moved_on() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver(0).unwrap();
    pair.lose(0).unwrap();
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.retransmit(Role::Consumer, cpid.as_str()).unwrap();
    let copy = pair.in_flight().len() - 1;
    match pair.deliver(copy) {
        Err(Error::Refused(r)) => assert_eq!(r.code(), Code::Transition, "{r}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(pair.provider(&ppid).unwrap().state(), State::Agreed);
    pair.provider_pid().expect("still one provider negotiation");
}
