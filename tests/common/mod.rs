//! Shared by the integration tests.
#![allow(dead_code)]

use dataspace::negotiation::{Negotiation, Role, State};
use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};

/// The provider's catalogue offer.
pub fn offer() -> MessageOffer {
    MessageOffer::new(
        "urn:uuid:d526561f-528e-4d5a-ae12-9a9dd9b7a815".parse().unwrap(),
        "urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88".parse().unwrap(),
    )
    .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")))
}

/// Another offer for the same dataset.
pub fn other_offer() -> MessageOffer {
    MessageOffer::new(
        "urn:uuid:6bcea82e-c509-443d-ba8c-8eef25984c07".parse().unwrap(),
        "urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88".parse().unwrap(),
    )
    .permit(Rule::new("use"))
}

pub const PPID: &str = "urn:uuid:a343fcbf-99fc-4ce8-8e9b-148c97605aab";
pub const CPID: &str = "urn:uuid:32541fe6-c580-409e-85a8-8a9a32fbe833";
pub const CONSUMER: &str = "did:web:consumer.example";
pub const PROVIDER: &str = "did:web:provider.example";

/// A stored negotiation of `role` in `state`, with both pids, as a snapshot would hold it.
pub fn stored(role: Role, state: State) -> Negotiation {
    let agreement = r#","agreement":{"@type":"Agreement","@id":"urn:uuid:e8dc8655-44c2-46ef-b701-4cffdc2faa44",
        "target":"urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88","assigner":"did:web:provider.example",
        "assignee":"did:web:consumer.example","timestamp":"2026-01-01T00:00:00Z",
        "permission":[{"action":"use"}]}"#;
    let termination = r#","termination":{"by":"provider","reason":[]}"#;
    let (counterparty, peer) = match role {
        Role::Provider => (CONSUMER, "https://consumer.example/dsp"),
        Role::Consumer => (PROVIDER, "https://provider.example/dsp"),
    };
    let text = format!(
        r#"{{"v":1,"type":"Negotiation","role":"{role}","state":"{state}","providerPid":"{PPID}",
        "consumerPid":"{CPID}","counterparty":"{counterparty}","peerAddress":"{peer}",
        "offer":{{"@type":"Offer","@id":"urn:offer:1","target":"urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88",
        "permission":[{{"action":"use"}}]}},"offeredBy":"provider"{}{},"revision":1,"enteredAt":0}}"#,
        if matches!(state, State::Agreed | State::Verified | State::Finalized) { agreement } else { "" },
        if state == State::Terminated { termination } else { "" },
    );
    Negotiation::from_snapshot(&text).unwrap()
}

/// The token of the specification's examples.
pub const TOKEN: &str = "TOKEN-ABCDEFG";

/// Where a pull consumer reads the data, as the specification's start example gives it.
pub fn provider_address() -> dataspace::transfer::DataAddress {
    dataspace::transfer::DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
        .with_endpoint("http://example.com")
        .with_property("authorization", dataspace::Secret::new(TOKEN))
        .with_property("authType", dataspace::Secret::new("bearer"))
}

/// Where a push provider sends the data.
pub fn consumer_address() -> dataspace::transfer::DataAddress {
    dataspace::transfer::DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
        .with_endpoint("https://consumer.example/inbox")
        .with_property("authorization", dataspace::Secret::new("CONSUMER-TOKEN"))
}

/// Negotiates [`offer`] to FINALIZED in `pair`; returns both negotiations' pids.
#[cfg(feature = "testing")]
pub fn finalized(
    pair: &mut dataspace::testing::Pair,
) -> (dataspace::id::ConsumerPid, dataspace::id::ProviderPid) {
    use dataspace::negotiation::Pending;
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
    pair.deliver_all().unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Verified(d)) => d.finalize(ctx),
        other => panic!("{other:?}"),
    })
    .unwrap();
    pair.deliver_all().unwrap();
    assert_eq!(pair.provider(&ppid).unwrap().state(), State::Finalized);
    (cpid, ppid)
}

pub const AGREEMENT: &str = "urn:uuid:e8dc8655-44c2-46ef-b701-4cffdc2faa44";

/// A stored pull transfer of `role` in `state`, with both pids, as a snapshot would hold it.
pub fn stored_transfer(role: Role, state: dataspace::transfer::State) -> dataspace::transfer::Transfer {
    use dataspace::transfer::State as S;
    let (counterparty, peer) = match role {
        Role::Provider => (CONSUMER, "https://consumer.example/dsp"),
        Role::Consumer => (PROVIDER, "https://provider.example/dsp"),
    };
    let address = r#","dataAddress":{"@type":"DataAddress","endpointType":"https://w3id.org/idsa/v4.1/HTTP",
        "endpoint":"http://example.com","endpointProperties":[{"@type":"EndpointProperty",
        "name":"authorization","value":"TOKEN-ABCDEFG"}]}"#;
    let text = format!(
        r#"{{"v":1,"type":"TransferProcess","role":"{role}","state":"{state}","providerPid":"{PPID}",
        "consumerPid":"{CPID}","counterparty":"{counterparty}","peerAddress":"{peer}",
        "agreementId":"{AGREEMENT}","target":"urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88",
        "format":"HttpData-PULL","push":false{}{}{},"revision":1,"enteredAt":0}}"#,
        if matches!(state, S::Started | S::Suspended | S::Completed) { address } else { "" },
        if state == S::Suspended { r#","suspension":{"by":"provider","reason":[]}"# } else { "" },
        if state == S::Terminated { r#","termination":{"by":"provider","reason":[]}"# } else { "" },
    );
    dataspace::transfer::Transfer::from_snapshot(&text).unwrap()
}

/// `role`'s counterparty, authenticated.
pub fn peer_of(role: Role) -> dataspace::Participant {
    dataspace::Participant::authenticated(
        match role {
            Role::Provider => CONSUMER,
            Role::Consumer => PROVIDER,
        }
        .parse()
        .unwrap(),
    )
}

/// Runs `f` with a fixed context for `role`.
pub fn with_ctx<T>(role: Role, f: impl FnOnce(&dataspace::Ctx<'_>) -> T) -> T {
    let local = match role {
        Role::Provider => PROVIDER,
        Role::Consumer => CONSUMER,
    }
    .parse()
    .unwrap();
    f(&dataspace::Ctx {
        now: dataspace::Timestamp::from_unix_millis(1_000),
        entropy: [1; 32],
        local: &local,
        callbacks: &|_| true,
    })
}
