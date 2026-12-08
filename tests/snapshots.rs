//! State survives a restart, and a stale or damaged snapshot is never used.
#![cfg(feature = "testing")]

mod common;

use common::{offer, stored};
use dataspace::negotiation::{Negotiation, Pending, Role, SnapshotError, State};
use dataspace::testing::{Error, Pair};

fn round_trip(n: &Negotiation) {
    let text = n.to_snapshot();
    assert!(text.starts_with(r#"{"v":1,"type":"Negotiation","#), "{text}");
    assert_eq!(&Negotiation::from_snapshot(&text).unwrap(), n);
}

#[test]
fn every_reached_state_round_trips_with_increasing_revisions() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    let mut seen = vec![pair.consumer(&cpid).unwrap()];
    pair.deliver(0).unwrap();
    let ppid = pair.provider_pid().unwrap();
    seen.push(pair.provider(&ppid).unwrap());
    pair.deliver_all().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    seen.push(pair.provider(&ppid).unwrap());
    pair.deliver_all().unwrap();
    seen.push(pair.consumer(&cpid).unwrap());
    pair.consumer_acts(&cpid, |n, ctx| match n.pending() {
        Some(Pending::Agreement(d)) => d.verify(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    seen.push(pair.consumer(&cpid).unwrap());
    pair.deliver_all().unwrap();
    seen.push(pair.provider(&ppid).unwrap());
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.finalize(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    seen.push(pair.provider(&ppid).unwrap());
    pair.deliver_all().unwrap();
    seen.push(pair.consumer(&cpid).unwrap());

    for n in &seen {
        round_trip(n);
    }
    let consumer: Vec<u64> =
        seen.iter().filter(|n| n.role() == Role::Consumer).map(Negotiation::revision).collect();
    // One per step that changes something: request 1, reply (learns providerPid) 2,
    // agreement 3, verify 4, finalized 5; the reply to the verification teaches nothing.
    assert_eq!(consumer, [1, 3, 4, 5]);
    for state in State::ALL {
        for role in Role::ALL {
            round_trip(&stored(role, state));
        }
    }
}

#[test]
fn a_second_decision_on_the_same_stored_value_is_not_saved() {
    let mut pair = Pair::new();
    pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let ppid = pair.provider_pid().unwrap();
    let stale = pair.provider(&ppid).unwrap();
    let decide = |_: &Negotiation, ctx: &dataspace::negotiation::Ctx<'_>| match stale.pending() {
        Some(Pending::Request(d)) => d.agree(&offer(), ctx),
        other => panic!("{other:?}"),
    };
    pair.provider_acts(&ppid, decide).unwrap();
    let again = pair.provider_acts(&ppid, decide).unwrap_err();
    assert_eq!(again, Error::Conflict { stored: stale.revision() + 1, attempted: stale.revision() + 1 });
    assert_eq!(pair.in_flight().len(), 1, "only the first agreement is sent");
}

fn tampered(from: &str, to: &str) -> Result<Negotiation, SnapshotError> {
    let text = stored(Role::Provider, State::Agreed).to_snapshot();
    assert!(text.contains(from), "{text}");
    Negotiation::from_snapshot(&text.replacen(from, to, 1))
}

#[test]
fn an_unknown_version_is_refused() {
    assert_eq!(tampered(r#""v":1"#, r#""v":2"#), Err(SnapshotError::Version(Some(2))));
    assert_eq!(tampered(r#""v":1,"#, ""), Err(SnapshotError::Version(None)));
}

#[test]
fn broken_invariants_are_refused() {
    let agreed = stored(Role::Provider, State::Agreed).to_snapshot();
    let without_agreement = {
        let mut v: serde_json::Value = serde_json::from_str(&agreed).unwrap();
        v.as_object_mut().unwrap().remove("agreement");
        v.to_string()
    };
    assert!(matches!(Negotiation::from_snapshot(&without_agreement), Err(SnapshotError::Invariant(_))));
    assert!(matches!(
        tampered(r#""state":"AGREED""#, r#""state":"TERMINATED""#),
        Err(SnapshotError::Invariant(_))
    ));
    assert!(matches!(tampered(r#""revision":1"#, r#""revision":0"#), Err(SnapshotError::Invariant(_))));
    let r = tampered(r#""state":"AGREED""#, r#""state":"PAUSED""#).unwrap_err();
    assert_eq!(
        r,
        SnapshotError::Field { path: "/state".into(), detail: "`state` has an unknown value".into() }
    );
    assert!(matches!(Negotiation::from_snapshot("not json"), Err(SnapshotError::Json(_))));
    let huge = " ".repeat(dataspace::negotiation::SNAPSHOT_MAX_BYTES + 1);
    assert_eq!(Negotiation::from_snapshot(&huge), Err(SnapshotError::TooLarge));
}

#[test]
fn a_damaged_store_stops_the_pair() {
    let mut pair = Pair::new();
    let cpid = pair.consumer_requests(offer()).unwrap();
    pair.tamper(Role::Consumer, cpid.as_str(), r#"{"v":9}"#.into()).unwrap();
    assert_eq!(pair.consumer(&cpid).unwrap_err(), Error::Snapshot(SnapshotError::Version(Some(9))));
}

#[test]
fn the_last_message_received_survives_a_restart() {
    let mut pair = Pair::new();
    pair.consumer_requests(offer()).unwrap();
    pair.deliver_all().unwrap();
    let provider = pair.provider(&pair.provider_pid().unwrap()).unwrap();
    let text = provider.to_snapshot();
    assert!(text.contains(r#""lastReceived":"request""#), "{text}");
    assert_eq!(Negotiation::from_snapshot(&text).unwrap(), provider);
    // A provider never receives an offer: a snapshot that says so is inconsistent.
    let offer_received = text.replace(r#""lastReceived":"request""#, r#""lastReceived":"offer""#);
    assert!(matches!(Negotiation::from_snapshot(&offer_received), Err(SnapshotError::Invariant(_))));
    let unknown = text.replace(r#""lastReceived":"request""#, r#""lastReceived":"gossip""#);
    assert!(matches!(Negotiation::from_snapshot(&unknown), Err(SnapshotError::Field { .. })));
}
