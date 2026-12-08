//! The provider's catalog service: one visibility decision behind every catalog, page,
//! dataset and offer answer, and cursors that grant nothing.

use dataspace::catalog::{
    AccessService, Catalog, CatalogRequest, DataService, Dataset, Distribution, Page, Service,
};
use dataspace::policy::{CatalogOffer, Rule};
use dataspace::{Code, Participant};
use serde_json::Value;

const A: &str = "did:web:a.example";
const B: &str = "did:web:b.example";

fn who(id: &str) -> Participant {
    Participant::authenticated(id.parse().unwrap())
}

fn dataset(n: usize) -> Dataset {
    Dataset::new(
        format!("urn:dataset:{n}").parse().unwrap(),
        CatalogOffer::new(format!("urn:offer:{n}").parse().unwrap()).permit(Rule::new("use")),
        Distribution::new("HttpData-PULL", AccessService::Service("urn:service:dsp".parse().unwrap())),
    )
}

/// `n` datasets; the one with index 1 is A's alone. A nested catalog holds dataset 100, also
/// A's alone, and dataset 101, everyone's.
fn catalog(n: usize) -> Catalog {
    let service =
        DataService::new("urn:service:dsp".parse().unwrap(), "https://provider.example/dsp".parse().unwrap());
    let nested = Catalog {
        participant_id: None,
        datasets: vec![dataset(100), dataset(101)],
        ..Catalog::new(
            "urn:catalog:nested".parse().unwrap(),
            "did:web:provider.example".parse().unwrap(),
            service.clone(),
        )
    };
    (0..n)
        .map(dataset)
        .fold(
            Catalog::new(
                "urn:catalog:root".parse().unwrap(),
                "did:web:provider.example".parse().unwrap(),
                service,
            ),
            Catalog::with_dataset,
        )
        .with_catalog(nested)
}

fn only_a_sees_private(who: &Participant, d: &Dataset) -> bool {
    !matches!(d.id.as_str(), "urn:dataset:1" | "urn:dataset:100") || who.id().as_str() == A
}

/// Every dataset id in a catalog answer, nested ones included.
fn ids(body: &str) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        for d in v["dataset"].as_array().into_iter().flatten() {
            out.push(d["@id"].as_str().unwrap().to_owned());
        }
        for c in v["catalog"].as_array().into_iter().flatten() {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(&serde_json::from_str(body).unwrap(), &mut out);
    out
}

#[test]
fn the_catalog_holds_only_what_the_requester_may_see() {
    let c = catalog(3);
    let service = Service::new(&c, &only_a_sees_private);
    let request = CatalogRequest::new();

    let for_a = service.catalog(&who(A), &request, Page::all()).unwrap();
    assert_eq!(
        ids(for_a.reply().body()),
        ["urn:dataset:0", "urn:dataset:1", "urn:dataset:2", "urn:dataset:100", "urn:dataset:101"]
    );
    let for_b = service.catalog(&who(B), &request, Page::all()).unwrap();
    assert_eq!(ids(for_b.reply().body()), ["urn:dataset:0", "urn:dataset:2", "urn:dataset:101"]);
    assert!(!for_b.reply().body().contains("urn:offer:1\""));
    assert_eq!(for_b.reply().status(), 200);
}

#[test]
fn a_hidden_dataset_is_answered_exactly_as_an_unknown_one() {
    let c = catalog(3);
    let service = Service::new(&c, &only_a_sees_private);
    assert_eq!(service.dataset(&who(A), "urn:dataset:1").unwrap().status(), 200);
    assert_eq!(service.dataset(&who(A), "urn:dataset:100").unwrap().status(), 200, "nested");

    for hidden in ["urn:dataset:1", "urn:dataset:100"] {
        let refusal = service.dataset(&who(B), hidden).unwrap_err();
        assert_eq!(refusal.code(), Code::HiddenDataset);
        let unknown = service.dataset(&who(B), "urn:dataset:404").unwrap_err();
        assert_eq!(unknown.code(), Code::UnknownDataset);
        assert_eq!(refusal.peer_reply(), unknown.peer_reply(), "{hidden}");
        assert_eq!(refusal.peer_reply().status(), 404);
        assert!(refusal.peer_reply().body().contains(r#""@type":"CatalogError""#));
        assert!(!refusal.peer_reply().body().contains("hidden"));
    }
    assert_eq!(service.dataset(&who(B), "not an id").unwrap_err().code(), Code::UnknownDataset);
}

#[test]
fn a_dataset_answer_is_the_dataset_document() {
    let c = catalog(1);
    let service = Service::new(&c, &only_a_sees_private);
    let reply = service.dataset(&who(B), "urn:dataset:0").unwrap();
    let read = Dataset::decode(reply.body().as_bytes(), &dataspace::Limits::default()).unwrap();
    assert_eq!(&read, c.dataset(&"urn:dataset:0".parse().unwrap()).unwrap());
}

#[test]
fn an_offer_is_found_only_through_a_visible_dataset() {
    let c = catalog(3);
    let service = Service::new(&c, &only_a_sees_private);
    let offer = service.offer(&who(A), &"urn:offer:1".parse().unwrap()).unwrap();
    assert_eq!(offer.target.as_str(), "urn:dataset:1");
    assert!(service.offer(&who(B), &"urn:offer:1".parse().unwrap()).is_none());
    assert!(service.offer(&who(B), &"urn:offer:100".parse().unwrap()).is_none(), "nested");
    assert!(service.offer(&who(B), &"urn:offer:101".parse().unwrap()).is_some(), "nested");
    assert!(service.offer(&who(A), &"urn:offer:9".parse().unwrap()).is_none());
}

#[test]
fn a_filter_is_refused() {
    let c = catalog(1);
    let service = Service::new(&c, &only_a_sees_private);
    let request = CatalogRequest { filter: vec![r#"{"keyword":"weather"}"#.into()] };
    let refusal = service.catalog(&who(A), &request, Page::all()).unwrap_err();
    assert_eq!((refusal.code(), refusal.status()), (Code::Filter, 400));
    assert_eq!(refusal.spec().section(), "6.2.1");
}

#[test]
fn pages_of_two_walk_the_visible_datasets() {
    // Five visible to B: 0, 2, 3, 4, 5.
    let c = catalog(6);
    let service = Service::new(&c, &only_a_sees_private);
    let request = CatalogRequest::new();
    let b = who(B);

    let first = service.catalog(&b, &request, Page::of(2)).unwrap();
    assert_eq!(
        ids(first.reply().body()),
        ["urn:dataset:0", "urn:dataset:2", "urn:dataset:101"],
        "nested on the first page"
    );
    assert_eq!((first.previous(), first.next()), (None, Some("c2")));
    let second = service.catalog(&b, &request, Page::of(2).after(first.next().unwrap())).unwrap();
    assert_eq!(ids(second.reply().body()), ["urn:dataset:3", "urn:dataset:4"]);
    assert_eq!((second.previous(), second.next()), (Some("c0"), Some("c4")));
    let third = service.catalog(&b, &request, Page::of(2).after(second.next().unwrap())).unwrap();
    assert_eq!(ids(third.reply().body()), ["urn:dataset:5"]);
    assert_eq!((third.previous(), third.next()), (Some("c2"), None));

    assert_eq!(
        second.link("https://provider.example/dsp/catalog/request").unwrap(),
        "<https://provider.example/dsp/catalog/request?continuationToken=c0>; rel=\"previous\", \
         <https://provider.example/dsp/catalog/request?continuationToken=c4>; rel=\"next\""
    );
    assert_eq!(service.catalog(&b, &request, Page::all()).unwrap().link("https://x.example"), None);
}

#[test]
fn a_cursor_grants_nothing() {
    let c = catalog(6);
    let service = Service::new(&c, &only_a_sees_private);
    let request = CatalogRequest::new();
    // A's first page ends before dataset 2; B replays A's cursor and gets B's own page.
    let a_next = service.catalog(&who(A), &request, Page::of(1)).unwrap().next().unwrap().to_owned();
    let page = service.catalog(&who(B), &request, Page::of(10).after(&a_next)).unwrap();
    assert!(ids(page.reply().body()).iter().all(|id| id != "urn:dataset:1" && id != "urn:dataset:100"));

    for forged in ["", "c", "c01", "x1", "c-1", "c1;rel=next", "c99999999999999999999999"] {
        let refusal = service.catalog(&who(B), &request, Page::of(2).after(forged)).unwrap_err();
        assert_eq!((refusal.code(), refusal.status()), (Code::Cursor, 400), "{forged:?}");
    }
    let past = service.catalog(&who(B), &request, Page::of(2).after("c99")).unwrap();
    assert_eq!(ids(past.reply().body()), Vec::<String>::new());
    assert_eq!(past.next(), None);
}

#[test]
fn a_catalog_without_visible_datasets_is_still_a_catalog() {
    let c = catalog(0);
    let service = Service::new(&c, &|_: &Participant, _: &Dataset| false);
    let page = service.catalog(&who(B), &CatalogRequest::new(), Page::all()).unwrap();
    let body: Value = serde_json::from_str(page.reply().body()).unwrap();
    assert_eq!(body["@type"], "Catalog");
    assert!(body.get("dataset").is_none());
    assert_eq!(body["service"][0]["endpointURL"], "https://provider.example/dsp");
}
