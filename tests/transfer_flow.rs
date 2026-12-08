//! Transfers end to end in the in-memory pair: pull and push, suspend and resume by either
//! side, early start, local termination, and the address rules of a start.
#![cfg(feature = "testing")]

mod common;

use common::{TOKEN, consumer_address, finalized, provider_address};
use dataspace::id::{ConsumerPid, ProviderPid};
use dataspace::testing::{Error, Pair};
use dataspace::transfer::{Pending, State, Transfer};
use dataspace::{Code, Reason, Role};

/// A finalized negotiation and a transfer request delivered: (consumer, provider) transfer pids.
fn requested(pair: &mut Pair, push: bool) -> (ConsumerPid, ProviderPid) {
    let (negotiation, _) = finalized(pair);
    let address = push.then(consumer_address);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", address).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_transfer_pid().unwrap();
    (cpid, ppid)
}

fn states(pair: &Pair, cpid: &ConsumerPid, ppid: &ProviderPid) -> (State, State) {
    (pair.consumer_transfer(cpid).unwrap().state(), pair.provider_transfer(ppid).unwrap().state())
}

#[test]
fn pull_transfer_goes_through_every_state() {
    let mut pair = Pair::new();
    let (cpid, ppid) = requested(&mut pair, false);
    assert_eq!(states(&pair, &cpid, &ppid), (State::Requested, State::Requested));

    pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
        Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Started, State::Started));
    let consumer = pair.consumer_transfer(&cpid).unwrap();
    assert!(!consumer.is_push());
    let token = consumer.data_address().and_then(|a| a.property("authorization")).unwrap();
    assert_eq!(token.expose(), TOKEN);

    pair.consumer_transfer_acts(&cpid, |t, ctx| t.suspend(Reason::new("Paused."), ctx)).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Suspended, State::Suspended));
    assert_eq!(pair.provider_transfer(&ppid).unwrap().suspension().unwrap().by(), Role::Consumer);

    // The provider resumes what the consumer suspended.
    pair.provider_transfer_acts(&ppid, |t, ctx| t.resume(None, ctx)).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Started, State::Started));
    assert!(pair.consumer_transfer(&cpid).unwrap().suspension().is_none());

    pair.consumer_transfer_acts(&cpid, Transfer::complete).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Completed, State::Completed));
}

#[test]
fn push_transfer_goes_through_every_state() {
    let mut pair = Pair::new();
    let (cpid, ppid) = requested(&mut pair, true);
    let provider = pair.provider_transfer(&ppid).unwrap();
    assert!(provider.is_push());
    assert_eq!(provider.data_address(), Some(&consumer_address()));
    assert_eq!(provider.target(), pair.consumer_transfer(&cpid).unwrap().target());

    pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
        Some(Pending::Request(d)) => d.start(None, ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Started, State::Started));

    pair.provider_transfer_acts(&ppid, |t, ctx| t.suspend(Reason::new("Maintenance.").with_code("M1"), ctx))
        .unwrap();
    pair.deliver_all().unwrap();
    let suspension = pair.consumer_transfer(&cpid).unwrap().suspension().cloned().unwrap();
    assert_eq!((suspension.by(), suspension.code()), (Role::Provider, Some("M1")));

    // The consumer resumes what the provider suspended: the table allows either side.
    pair.consumer_transfer_acts(&cpid, |t, ctx| t.resume(None, ctx)).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Started, State::Started));

    pair.provider_transfer_acts(&ppid, Transfer::complete).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(states(&pair, &cpid, &ppid), (State::Completed, State::Completed));
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().data_address(), Some(&consumer_address()));
}

#[test]
fn a_start_that_overtakes_the_201_is_accepted() {
    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.deliver(0).unwrap(); // the request; its 201 stays in flight
    let ppid = pair.provider_transfer_pid().unwrap();
    pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
        Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver(1).unwrap(); // the start, before the 201
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().provider_pid(), Some(&ppid));
    let revision = pair.consumer_transfer(&cpid).unwrap().revision();
    pair.deliver_all().unwrap(); // the late 201 and the start's 200
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().revision(), revision, "the late 201 changes nothing");
    assert_eq!(states(&pair, &cpid, &ppid), (State::Started, State::Started));
}

#[test]
fn a_request_never_answered_ends_locally() {
    let mut pair = Pair::new();
    let (negotiation, _) = finalized(&mut pair);
    let cpid = pair.consumer_requests_transfer(&negotiation, "HttpData-PULL", None).unwrap();
    pair.drop_in_flight();
    pair.consumer_transfer_acts(&cpid, |t, ctx| t.terminate(Reason::new("No answer."), ctx)).unwrap();
    assert!(pair.in_flight().is_empty(), "nobody to address");
    let t = pair.consumer_transfer(&cpid).unwrap();
    assert_eq!(t.state(), State::Terminated);
    assert!(t.retransmit().is_none());
}

#[test]
fn either_side_terminates_from_requested_started_and_suspended() {
    for (at, by) in [
        (State::Requested, Role::Provider),
        (State::Started, Role::Consumer),
        (State::Suspended, Role::Provider),
    ] {
        let mut pair = Pair::new();
        let (cpid, ppid) = requested(&mut pair, false);
        if at != State::Requested {
            pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
                Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
                other => panic!("{other:?}"),
            })
            .unwrap();
            pair.deliver_all().unwrap();
        }
        if at == State::Suspended {
            pair.consumer_transfer_acts(&cpid, |t, ctx| t.suspend(Reason::none(), ctx)).unwrap();
            pair.deliver_all().unwrap();
        }
        assert_eq!(states(&pair, &cpid, &ppid), (at, at));
        let reason = Reason::new("Stop.").with_code("S");
        match by {
            Role::Provider => pair.provider_transfer_acts(&ppid, |t, ctx| t.terminate(reason, ctx)),
            Role::Consumer => pair.consumer_transfer_acts(&cpid, |t, ctx| t.terminate(reason, ctx)),
        }
        .unwrap();
        pair.deliver_all().unwrap();
        assert_eq!(states(&pair, &cpid, &ppid), (State::Terminated, State::Terminated), "from {at}");
        let notice = pair.consumer_transfer(&cpid).unwrap().termination().cloned().unwrap();
        assert_eq!((notice.by(), notice.code()), (by, Some("S")));
        assert!(pair.provider_transfer(&ppid).unwrap().suspension().is_none());
    }
}

fn refused(result: Result<(), Error>) -> Code {
    match result {
        Err(Error::Refused(r)) => r.code(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_start_has_an_address_exactly_when_the_rules_say() {
    // Pull: the first start needs an address.
    let mut pair = Pair::new();
    let (_, ppid) = requested(&mut pair, false);
    let start = |address| {
        move |t: &dataspace::transfer::Transfer, ctx: &dataspace::Ctx<'_>| match t.pending() {
            Some(Pending::Request(d)) => d.start(address, ctx),
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(refused(pair.provider_transfer_acts(&ppid, start(None))), Code::Field);

    // Push: the consumer gave the address; the provider's start carries none.
    let mut pair = Pair::new();
    let (cpid, ppid) = requested(&mut pair, true);
    assert_eq!(refused(pair.provider_transfer_acts(&ppid, start(Some(provider_address())))), Code::Field);
    pair.provider_transfer_acts(&ppid, start(None)).unwrap();
    pair.deliver_all().unwrap();
    pair.provider_transfer_acts(&ppid, |t, ctx| t.suspend(Reason::none(), ctx)).unwrap();
    pair.deliver_all().unwrap();

    // A consumer resumes without an address.
    let resume = pair.consumer_transfer_acts(&cpid, |t, ctx| t.resume(Some(consumer_address()), ctx));
    assert_eq!(refused(resume), Code::Field);
}

#[test]
fn a_pull_provider_may_resume_with_a_fresh_token() {
    let mut pair = Pair::new();
    let (cpid, ppid) = requested(&mut pair, false);
    pair.provider_transfer_acts(&ppid, |t, ctx| match t.pending() {
        Some(Pending::Request(d)) => d.start(Some(provider_address()), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.provider_transfer_acts(&ppid, |t, ctx| t.suspend(Reason::none(), ctx)).unwrap();
    pair.deliver_all().unwrap();
    let fresh = dataspace::transfer::DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
        .with_endpoint("http://example.com")
        .with_property("authorization", dataspace::Secret::new("FRESH"));
    pair.provider_transfer_acts(&ppid, |t, ctx| t.resume(Some(fresh.clone()), ctx)).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer_transfer(&cpid).unwrap().data_address(), Some(&fresh));
}

#[test]
fn local_actions_outside_the_table_are_refused() {
    let mut pair = Pair::new();
    let (cpid, ppid) = requested(&mut pair, false);
    // REQUESTED: nothing to suspend, complete or resume.
    assert_eq!(
        refused(pair.consumer_transfer_acts(&cpid, |t, ctx| t.suspend(Reason::none(), ctx))),
        Code::Transition
    );
    assert_eq!(refused(pair.consumer_transfer_acts(&cpid, Transfer::complete)), Code::Transition);
    assert_eq!(refused(pair.provider_transfer_acts(&ppid, |t, ctx| t.resume(None, ctx))), Code::Transition);
    // The consumer has no decision to take.
    assert!(pair.consumer_transfer(&cpid).unwrap().pending().is_none());
}
