//! From the provider's catalog to a FINALIZED negotiation: the consumer reads the catalog and
//! asks for an offer; the provider agrees to the offer its own catalog holds.
#![cfg(feature = "testing")]

use dataspace::catalog::{
    AccessService, Catalog, CatalogRequest, DataService, Dataset, Distribution, Page, Service,
};
use dataspace::negotiation::{Pending, State};
use dataspace::policy::{CatalogOffer, Rule};
use dataspace::testing::Pair;
use dataspace::{Limits, Participant};

#[test]
fn an_offer_from_the_catalog_negotiates_to_finalized() {
    let mut pair = Pair::new();
    let dsp =
        DataService::new("urn:service:dsp".parse().unwrap(), "https://provider.example/dsp".parse().unwrap());
    let offer = CatalogOffer::new("urn:offer:weather".parse().unwrap()).permit(Rule::new("use"));
    let dataset = Dataset::new(
        "urn:dataset:weather".parse().unwrap(),
        offer,
        Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
    );
    let catalog =
        Catalog::new("urn:catalog".parse().unwrap(), pair.provider_id().clone(), dsp).with_dataset(dataset);
    let service = Service::new(&catalog, &|_: &Participant, _: &Dataset| true);
    let consumer = Participant::authenticated(pair.consumer_id().clone());

    // Consumer: read the catalog, pick the offer.
    let page = service.catalog(&consumer, &CatalogRequest::new(), Page::all()).unwrap();
    let read = Catalog::decode(page.reply().body().as_bytes(), &Limits::default()).unwrap();
    let (dataset_id, offer_id) = (&read.datasets[0].id, &read.datasets[0].offers[0].id);
    let request = read
        .negotiation_request(dataset_id, offer_id, "https://consumer.example/dsp".parse().unwrap())
        .unwrap();
    assert_eq!(
        (&request.provider, request.provider_address.as_str()),
        (pair.provider_id(), "https://provider.example/dsp")
    );

    let cpid = pair.consumer_requests(request.offer).unwrap();
    pair.deliver_all().unwrap();
    // Provider: agree to the offer its catalog holds for this consumer.
    let ppid = pair.provider_pid().unwrap();
    let authoritative = service.offer(&consumer, offer_id).unwrap();
    pair.provider_acts(&ppid, |n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.agree(&authoritative, ctx),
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
    assert_eq!(pair.consumer(&cpid).unwrap().state(), State::Finalized);
    assert_eq!(pair.consumer(&cpid).unwrap().agreement().unwrap().target.as_str(), "urn:dataset:weather");
}

#[test]
fn no_request_without_provider_dataset_or_offer() {
    let dsp = DataService::new("urn:s".parse().unwrap(), "https://p.example/dsp".parse().unwrap());
    let offer = CatalogOffer::new("urn:o".parse().unwrap()).permit(Rule::new("use"));
    let d = Dataset::new(
        "urn:d".parse().unwrap(),
        offer,
        Distribution::new("F", AccessService::Service("urn:unknown".parse().unwrap())),
    );
    let c = Catalog::new("urn:c".parse().unwrap(), "did:web:p.example".parse().unwrap(), dsp).with_dataset(d);
    let cb = || "https://c.example/dsp".parse().unwrap();
    let (d, o) = ("urn:d".parse().unwrap(), "urn:o".parse().unwrap());
    // The distribution's service is unknown: the catalog's own data service is the address.
    assert_eq!(
        c.negotiation_request(&d, &o, cb()).unwrap().provider_address.as_str(),
        "https://p.example/dsp"
    );
    assert!(c.negotiation_request(&"urn:x".parse().unwrap(), &o, cb()).is_none());
    assert!(c.negotiation_request(&d, &"urn:x".parse().unwrap(), cb()).is_none());
    let anonymous = Catalog { participant_id: None, ..c };
    assert!(anonymous.negotiation_request(&d, &o, cb()).is_none());
}
