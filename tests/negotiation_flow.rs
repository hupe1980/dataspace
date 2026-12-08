//! Whole negotiations between a consumer and a provider in memory.
#![cfg(feature = "testing")]

mod common;

use common::{offer, other_offer};
use dataspace::Refusal;
use dataspace::negotiation::{
    Cause::{Received, Sent},
    Ctx, MessageKind as K, Negotiation, Pending, Reason, Role, State, Step, Transition,
};
use dataspace::testing::Pair;

fn t(from: Option<State>, to: State, cause: dataspace::negotiation::Cause) -> Transition {
    Transition { from, to, cause }
}

use Role::{Consumer as C, Provider as P};
use State::{Accepted, Agreed, Finalized, Offered, Requested, Terminated, Verified};

#[test]
fn consumer_initiated_happy_path() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    assert_eq!(pair.take_transitions(), [(C, t(None, Requested, Sent(K::Request)))]);

    pair.deliver_all().unwrap();
    assert_eq!(pair.take_transitions(), [(P, t(None, Requested, Received(K::Request)))]);
    let ppid = pair.provider_pid().unwrap();
    assert_eq!(
        pair.consumer(&cpid).unwrap().provider_pid(),
        Some(&ppid),
        "the 201 reply names the provider's pid"
    );

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => {
            assert_eq!(d.offer(), &offer());
            d.agree(&offer(), ctx)
        }
        other => panic!("{other:?}"),
    })
    .unwrap();
    assert_eq!(pair.take_transitions(), [(P, t(Some(Requested), Agreed, Sent(K::Agreement)))]);

    pair.deliver_all().unwrap();
    assert_eq!(pair.take_transitions(), [(C, t(Some(Requested), Agreed, Received(K::Agreement)))]);

    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => {
            assert_eq!(d.agreement().target, offer().target);
            d.verify(ctx)
        }
        other => panic!("{other:?}"),
    })
    .unwrap();
    assert_eq!(pair.take_transitions(), [(C, t(Some(Agreed), Verified, Sent(K::Verification)))]);

    pair.deliver_all().unwrap();
    assert_eq!(pair.take_transitions(), [(P, t(Some(Agreed), Verified, Received(K::Verification))),]);

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => {
            assert_eq!(d.agreement().target, offer().target);
            d.finalize(ctx)
        }
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(
        pair.take_transitions(),
        [
            (P, t(Some(Verified), Finalized, Sent(K::Finalized))),
            (C, t(Some(Verified), Finalized, Received(K::Finalized))),
        ]
    );

    let (consumer, provider) = (pair.consumer(&cpid).unwrap(), pair.provider(&ppid).unwrap());
    assert_eq!(consumer.state(), Finalized);
    assert_eq!(provider.state(), Finalized);
    let agreement = consumer.agreement().unwrap();
    assert_eq!(Some(agreement), provider.agreement());
    assert_eq!(agreement.assigner, *pair.provider_id());
    assert_eq!(agreement.assignee, *pair.consumer_id());
    assert_eq!(agreement.permission, offer().permission);
    assert!(consumer.pending().is_none() && provider.pending().is_none());
}

#[test]
fn provider_initiated_happy_path() {
    let mut pair = Pair::new();
    let ppid = pair.provider_offers(offer()).unwrap();
    assert_eq!(pair.take_transitions(), [(P, t(None, Offered, Sent(K::Offer)))]);
    pair.deliver_all().unwrap();
    assert_eq!(pair.take_transitions(), [(C, t(None, Offered, Received(K::Offer)))]);
    let cpid = pair.consumer_pid().unwrap();
    assert_eq!(pair.provider(&ppid).unwrap().consumer_pid(), Some(&cpid));

    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Offer(d)) => d.accept(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(
        pair.take_transitions(),
        [
            (C, t(Some(Offered), Accepted, Sent(K::Accepted))),
            (P, t(Some(Offered), Accepted, Received(K::Accepted))),
        ]
    );

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Accepted(d)) => d.agree(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => d.verify(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.finalize(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap().state(), Finalized);
    assert_eq!(pair.provider(&ppid).unwrap().state(), Finalized);
}

#[test]
fn counter_offers_go_back_and_forth() {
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
    let consumer = pair.consumer(&cpid).unwrap();
    assert_eq!((consumer.state(), consumer.offer(), consumer.offered_by()), (Offered, &other_offer(), P));

    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Offer(d)) => d.counter(offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    let provider = pair.provider(&ppid).unwrap();
    assert_eq!((provider.state(), provider.offered_by()), (Requested, C));

    // The provider's catalogue now says `other_offer`: the consumer's copy does not match.
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => {
            let refused = d.agree(&other_offer(), ctx).unwrap_err();
            assert_eq!(refused.code().as_str(), "negotiation.offer-mismatch");
            n.terminate(Reason::new("The offer is no longer available.").with_code("gone"), ctx)
        }
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    let consumer = pair.consumer(&cpid).unwrap();
    assert_eq!(consumer.state(), Terminated);
    let termination = consumer.termination().unwrap();
    assert_eq!((termination.by(), termination.code()), (P, Some("gone")));
    assert_eq!(termination.reason(), ["The offer is no longer available."]);
}

#[test]
fn decision_survives_restart() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();

    // The provider stores, restarts, and decides much later from the stored text alone.
    let text = pair.provider(&ppid).unwrap().to_snapshot();
    let restarted = Negotiation::from_snapshot(&text).unwrap();
    pair.provider_acts(&ppid, |_, ctx| match restarted.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap().state(), Agreed);
}

#[test]
fn early_callback() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver(0).unwrap(); // the request; its 201 reply is now in flight
    assert!(pair.in_flight()[0].is_reply());
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();

    // The agreement overtakes the 201 reply.
    assert!(pair.consumer(&cpid).unwrap().provider_pid().is_none());
    pair.deliver(1).unwrap();
    let consumer = pair.consumer(&cpid).unwrap();
    assert_eq!(consumer.state(), Agreed);
    assert_eq!(consumer.provider_pid(), Some(&ppid), "learned from the callback");

    // The late reply changes nothing, not even the revision: no store write.
    pair.deliver(0).unwrap();
    let late = pair.consumer(&cpid).unwrap();
    assert_eq!((late.state(), late.provider_pid()), (Agreed, Some(&ppid)));
    assert_eq!(late.revision(), consumer.revision());
    assert!(pair.take_transitions().iter().all(|(_, t)| t.to != Requested || t.from.is_none()));
}

#[test]
fn a_lost_message_is_sent_again() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.drop_in_flight();
    assert_eq!(pair.consumer(&cpid).unwrap().state(), Requested);
    pair.retransmit(P, ppid.as_str()).unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap().state(), Agreed);
}

/// Drives a fresh pair to `state` on both sides (as far as both sides share it).
fn reach(state: State) -> (Pair, dataspace::id::ConsumerPid, dataspace::id::ProviderPid) {
    let mut pair = Pair::new();
    if state == Offered {
        let ppid = pair.provider_offers(offer()).unwrap();
        pair.deliver_all().unwrap();
        let cpid = pair.consumer_pid().unwrap();
        return (pair, cpid, ppid);
    }
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    if state == Requested {
        return (pair, cpid, ppid);
    }
    if state == Accepted {
        pair.provider_acts(&ppid, |n, ctx| match n.pending() {
            Some(Pending::Request(d)) => d.counter(offer(), ctx),
            other => panic!("{other:?}"),
        })
        .unwrap();
        pair.deliver_all().unwrap();
        pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
            Some(Pending::Offer(d)) => d.accept(ctx),
            other => panic!("{other:?}"),
        })
        .unwrap();
        pair.deliver_all().unwrap();
        return (pair, cpid, ppid);
    }
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    if state == Verified {
        // The consumer verifies; the verification is still on its way.
        pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
            Some(Pending::Agreement(d)) => d.verify(ctx),
            other => panic!("{other:?}"),
        })
        .unwrap();
    }
    (pair, cpid, ppid)
}

fn terminate(n: &Negotiation, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    n.terminate(Reason::none(), ctx)
}

#[test]
fn either_party_terminates_from_every_non_terminal_state() {
    for state in [Requested, Offered, Accepted, Agreed, Verified] {
        for by in Role::ALL {
            if state == Verified && by == P {
                continue; // a provider is never VERIFIED at rest: it finalizes in the same step
            }
            let (mut pair, cpid, ppid) = reach(state);
            let before = match by {
                C => pair.consumer(&cpid).unwrap().state(),
                P => pair.provider(&ppid).unwrap().state(),
            };
            assert_eq!(before, state, "{by} reached {state}");
            match by {
                C => pair.consumer_acts(&cpid, terminate).unwrap(),
                P => pair.provider_acts(&ppid, terminate).unwrap(),
            }
            if state == Verified {
                pair.drop_in_flight(); // the verification is lost; the provider stays AGREED
                pair.retransmit(C, cpid.as_str()).unwrap();
            }
            pair.deliver_all().unwrap_or_else(|e| panic!("{by} in {state}: {e}"));
            let (consumer, provider) = (pair.consumer(&cpid).unwrap(), pair.provider(&ppid).unwrap());
            assert_eq!((consumer.state(), provider.state()), (Terminated, Terminated), "{by} in {state}");
            assert_eq!(consumer.termination().unwrap().by(), by);
            assert_eq!(provider.termination().unwrap().by(), by);
            assert!(consumer.terminate(Reason::none(), &ctx_for_tests()).is_err(), "terminal is final");
        }
    }
}

fn ctx_for_tests() -> dataspace::negotiation::Ctx<'static> {
    static LOCAL: std::sync::LazyLock<dataspace::id::ParticipantId> =
        std::sync::LazyLock::new(|| common::CONSUMER.parse().unwrap());
    dataspace::negotiation::Ctx {
        now: dataspace::Timestamp::from_unix_millis(0),
        entropy: [7; 32],
        local: &LOCAL,
        callbacks: &dataspace::callback::https_only,
    }
}

#[test]
fn a_consumer_walks_away_before_the_provider_answers() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver(0).unwrap(); // the provider has it …
    pair.drop_in_flight(); // … but its 201 is lost
    pair.consumer_acts(&cpid, |n, ctx| n.terminate(Reason::new("no answer"), ctx)).unwrap();
    assert_eq!(pair.in_flight().len(), 0, "nobody to tell");
    let consumer = pair.consumer(&cpid).unwrap();
    assert_eq!(consumer.state(), Terminated);
    assert!(consumer.retransmit().is_none(), "nothing left to send again");

    // The provider answers late: the consumer has ended it.
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(other_offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    match pair.deliver(0) {
        Err(dataspace::testing::Error::Refused(r)) => assert_eq!(r.code(), dataspace::Code::Terminal, "{r}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_provider_withdraws_an_unanswered_first_offer() {
    let mut pair = Pair::new();
    let ppid = pair.provider_offers(offer()).unwrap();
    pair.drop_in_flight();
    pair.provider_acts(&ppid, |n, ctx| n.terminate(Reason::none(), ctx)).unwrap();
    assert_eq!(pair.in_flight().len(), 0);
    let provider = pair.provider(&ppid).unwrap();
    assert_eq!((provider.state(), provider.retransmit()), (Terminated, None));
    assert_eq!(
        pair.take_transitions().last().map(|(_, t)| *t),
        Some(t(Some(Offered), Terminated, Sent(K::Termination)))
    );
}

/// After the consumer's verification the provider may still end the negotiation, as the
/// protocol allows from VERIFIED; the verification itself sends nothing.
#[test]
fn a_provider_may_terminate_after_the_verification() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => d.verify(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver(0).unwrap(); // the verification; its reply stays in flight
    assert_eq!(pair.in_flight().len(), 1, "only the reply: {}", pair.describe());
    assert!(pair.in_flight()[0].is_reply());
    pair.deliver_all().unwrap();

    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.terminate(Reason::new("We cannot serve it after all."), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.provider(&ppid).unwrap().state(), Terminated);
    assert_eq!(pair.consumer(&cpid).unwrap().state(), Terminated);
}
