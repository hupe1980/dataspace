//! What the Dataspace Protocol TCK (v1.0.3) expects of a connector under test.
//!
//! The TCK plays one side of each protocol and expects the connector to play the other,
//! test by test: offer here, terminate there, refuse a message somewhere else. It names the
//! test by the dataset of a negotiation and the agreement of a transfer, as the ids in
//! `tck.properties`. [`Tck`] does what each test expects and trades like [`Trade`]
//! everywhere else; the refusals the negative tests expect come from the crate unchanged.

use dataspace::Role;
use dataspace::catalog::{AccessService, DataService, Dataset, Distribution};
use dataspace::id::ParticipantId;
use dataspace::negotiation::{self, Negotiation};
use dataspace::policy::{CatalogOffer, Rule};
use dataspace::transfer::{self, Transfer};
use serde_json::json;

use crate::connector::{Act, Connector, Event, Policy, Trade};

/// The TCK's participant id: the `providerId` of its triggers and the party of its agreements.
pub const PARTICIPANT: &str = "TCK_PARTICIPANT";

/// The TCK's scripts, over [`Trade`].
pub struct Tck;

impl Policy for Tck {
    fn negotiation(&self, c: &Connector, n: &Negotiation, event: Event<negotiation::Transition>) -> Vec<Act> {
        negotiation_script(n.offer().target.as_str(), event).unwrap_or_else(|| Trade.negotiation(c, n, event))
    }

    fn transfer(&self, c: &Connector, t: &Transfer, event: Event<transfer::Transition>) -> Vec<Act> {
        transfer_script(t.agreement_id().as_str(), event).unwrap_or_else(|| Trade.transfer(c, t, event))
    }

    /// The TCK's consumer-side transfer tests assume agreements `ATPC…` with the TCK exist.
    fn unknown_agreement(
        &self,
        local: &ParticipantId,
        provider: &str,
        address: &str,
        id: &str,
    ) -> Option<Negotiation> {
        id.starts_with("ATPC").then(|| finalized(Role::Consumer, id, provider, local.as_str(), address))?
    }
}

/// The negotiation tests whose connector does something other than trade.
// One arm per behaviour, as the TCK's tests read.
#[allow(clippy::match_same_arms)]
fn negotiation_script(dataset: &str, event: Event<negotiation::Transition>) -> Option<Vec<Act>> {
    use Act::{Counter, Offer, Terminate};
    use negotiation::{Cause::Received, MessageKind as K};
    // What happened: the message received, and whether it started the negotiation.
    let happened = match event {
        Event::Received(t) => match t.cause {
            Received(kind) => Some((kind, t.from.is_none())),
            negotiation::Cause::Sent(_) => return None,
        },
        Event::Acknowledged => None,
    };
    Some(match (dataset, happened) {
        // Provider: the TCK requests dataset ACN…; offer instead of agreeing, or end it.
        ("ACN0101" | "ACN0103" | "ACN0204" | "ACN0206" | "ACN0302" | "ACN0303", Some((K::Request, _))) => {
            vec![Offer]
        }
        ("ACN0102" | "ACN0304", Some((K::Request, true))) => vec![Offer],
        // ACN0102: on the TCK's counter-offer.
        ("ACN0102", Some((K::Request, false)))
        | ("ACN0201", Some((K::Request, _)))
        | ("ACN0206", Some((K::Accepted, _))) => vec![Terminate],
        ("ACN0205", Some((K::Request, _))) => vec![Offer, Terminate],
        ("ACN0207", Some((K::Verification, _))) => vec![Terminate],
        // Nothing: the TCK sends next, or tests a refusal of what it sends.
        ("ACN0202", _) | ("ACN0303", Some((K::Accepted, _))) | ("ACN0304", Some((K::Request, false))) => {
            vec![]
        }
        // Consumer: the TCK offers or agrees to dataset ACNC….
        ("ACNC0102", Some((K::Offer, _))) => vec![Counter],
        ("ACNC0103", Some((K::Offer, _))) | ("ACNC0203", Some((K::Agreement, _))) => vec![Terminate],
        ("ACNC0202", None) => vec![Terminate],
        ("ACNC0204" | "ACNC0302" | "ACNC0303", Some((K::Offer, _)))
        | ("ACNC0306", Some((K::Agreement, _))) => {
            vec![]
        }
        _ => return None,
    })
}

/// The transfer tests whose connector does something other than start and wait.
// One arm per behaviour, as the TCK's tests read.
#[allow(clippy::match_same_arms)]
fn transfer_script(agreement: &str, event: Event<transfer::Transition>) -> Option<Vec<Act>> {
    use Act::{Complete, Resume, Start, Suspend, Terminate};
    use transfer::{Cause::Received, MessageKind as K, State};
    let requested = matches!(event, Event::Received(t) if t.from.is_none());
    let started = matches!(event, Event::Received(t) if t.cause == Received(K::Start) && t.from == Some(State::Requested));
    Some(match agreement {
        // Provider: the TCK requests a transfer under ATP….
        "ATP0101" if requested => vec![Start, Terminate],
        "ATP0102" if requested => vec![Start, Complete],
        "ATP0103" if requested => vec![Start, Suspend, Terminate],
        "ATP0104" if requested => vec![Start, Suspend, Resume, Complete],
        "ATP0105" if requested => vec![Terminate],
        "ATP0205" | "ATP0301" | "ATP0302" => vec![],
        // Consumer: the TCK starts the transfer the connector requested under ATPC….
        "ATPC0201" if started => vec![Terminate],
        "ATPC0202" if started => vec![Complete],
        "ATPC0203" if started => vec![Suspend, Terminate],
        "ATPC0205" if matches!(event, Event::Acknowledged) => vec![Terminate],
        _ => return None,
    })
}

/// The datasets the TCK asks for: CAT0101 and CAT0102 (CAT0103 must not exist) and one per
/// provider negotiation test, each with the offer `CD123:<dataset>:456`.
pub fn datasets(service: &DataService) -> impl Iterator<Item = Dataset> + '_ {
    let negotiations =
        ["0101", "0102", "0103", "0104", "0201", "0202", "0203", "0204", "0205", "0206", "0207"]
            .into_iter()
            .chain(["0301", "0302", "0303", "0304"])
            .map(|n| format!("ACN{n}"));
    ["CAT0101".to_owned(), "CAT0102".to_owned()].into_iter().chain(negotiations).filter_map(move |id| {
        let offer = CatalogOffer::new(format!("CD123:{id}:456").parse().ok()?).permit(Rule::new("use"));
        let distribution = Distribution::new("HttpData-PULL", AccessService::Service(service.id.clone()));
        Some(Dataset::new(id.parse().ok()?, offer, distribution))
    })
}

/// The agreements the TCK's provider-side transfer tests assume, with the TCK as consumer.
pub fn provider_agreements(local: &ParticipantId) -> Vec<Negotiation> {
    let ids = ["0101", "0102", "0103", "0104", "0105", "0201", "0202", "0203", "0204", "0205"]
        .into_iter()
        .chain(["0301", "0302", "0303", "0304", "0305", "0306"]);
    ids.filter_map(|n| {
        finalized(Role::Provider, &format!("ATP{n}"), local.as_str(), PARTICIPANT, "http://localhost:8083")
    })
    .collect()
}

/// A FINALIZED negotiation holding agreement `id` between `provider` and `consumer`, as this
/// connector's store would hold it had it negotiated the agreement: read from a snapshot.
fn finalized(role: Role, id: &str, provider: &str, consumer: &str, peer: &str) -> Option<Negotiation> {
    let counterparty = if role == Role::Provider { consumer } else { provider };
    let snapshot = json!({
        "v": 1, "type": "Negotiation", "role": role.as_str(), "state": "FINALIZED",
        "providerPid": format!("urn:tck:{id}:provider"), "consumerPid": format!("urn:tck:{id}:consumer"),
        "counterparty": counterparty, "peerAddress": peer,
        "offer": { "@type": "Offer", "@id": format!("urn:tck:offer:{id}"), "target": "urn:tck:dataset",
                   "permission": [{ "action": "use" }] },
        "offeredBy": "provider",
        "agreement": { "@type": "Agreement", "@id": id, "target": "urn:tck:dataset", "assigner": provider,
                       "assignee": consumer, "timestamp": "2026-01-01T00:00:00Z", "permission": [{ "action": "use" }] },
        "revision": 1, "enteredAt": 0
    });
    Negotiation::from_snapshot(&snapshot.to_string()).ok()
}
