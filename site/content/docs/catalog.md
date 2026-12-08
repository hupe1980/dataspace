+++
title = "Catalog"
description = "Publish datasets and their offers, answer each participant with what it may see, read a provider's catalog."
weight = 10
+++

A catalog lists a provider's datasets, each with its offers and distributions. dataspace
builds and reads DCAT catalogs in the 2025-1 form, answers every request through one
visibility decision of yours, and turns an offer a consumer picked into a
[negotiation](@/docs/negotiation.md) request.

## Building a catalog

{% <rust> %}
```rust
# let my_id: dataspace::id::ParticipantId = "did:web:provider.example".parse()?;
use dataspace::catalog::{AccessService, Catalog, DataService, Dataset, Distribution};
use dataspace::policy::{CatalogOffer, Constraint, Operator, Rule};

let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
let weather = Dataset::new(
    "urn:dataset:weather".parse()?,
    CatalogOffer::new("urn:offer:weather-research".parse()?)
        .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research"))),
    Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
)
.titled("Weather, hourly")?
.described("Hourly measurements of 400 stations.")?;

let catalog = Catalog::new("urn:catalog:main".parse()?, my_id, dsp).with_dataset(weather);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

A dataset has at least one offer and one distribution, and an offer in a catalog has no
`target`: its dataset is the target `[DSP §5.3.2]`. Dublin Core and DCAT metadata — `dct:title`,
`dcat:keyword`, any `dct:` or `dcat:` key that is not a term of the protocol — goes in
`metadata` and is written as given.

## Answering requests

One `Service` answers the catalog request, every page and every dataset request, from one
decision: may this participant see this dataset?

{% <rust> %}
```rust
# use std::collections::HashMap;
# use dataspace::catalog::{AccessService, Catalog, CatalogRequest, DataService, Distribution};
# use dataspace::id::{DatasetId, ParticipantId};
# use dataspace::policy::{CatalogOffer, Rule};
# #[derive(Debug)]
# struct Answered;
# impl std::fmt::Display for Answered {
#     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("answered") }
# }
# impl std::error::Error for Answered {}
# fn respond<R>(_: R) -> Answered { Answered }
# struct Entitlements;
# impl Entitlements {
#     fn allows(&self, _: &ParticipantId, _: &DatasetId) -> bool { true }
# }
# let entitlements = Entitlements;
# let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
# let weather = Dataset::new(
#     "urn:dataset:weather".parse()?,
#     CatalogOffer::new("urn:offer:weather".parse()?).permit(Rule::new("use")),
#     Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
# );
# let catalog = Catalog::new("urn:catalog:main".parse()?, "did:web:provider.example".parse()?, dsp)
#     .with_dataset(weather);
# let from = Participant::authenticated("did:web:consumer.example".parse()?);
# let body = Message::Request(CatalogRequest::new()).encode().into_bytes();
# let query: HashMap<&str, &str> = HashMap::new();
# let mut headers = HashMap::new();
# let id = "urn:dataset:weather";
use dataspace::catalog::{Dataset, Message, Page, Service};
use dataspace::{Limits, Participant};

let visible = |who: &Participant, d: &Dataset| entitlements.allows(who.id(), &d.id);
let service = Service::new(&catalog, &visible);

// POST /catalog/request
let Message::Request(request) = Message::decode(&body, &Limits::default())? else {
    return Err("not a catalog request".into());
};
let page = Page::of(50);
let page = match query.get("continuationToken") { Some(c) => page.after(c), None => page };
let answer = service.catalog(&from, &request, page)
    .map_err(|refusal| respond(refusal.peer_reply()))?;
if let Some(link) = answer.link("https://provider.example/dsp/catalog/request") {
    headers.insert("Link", link);
}
# assert_eq!(answer.reply().status(), 200);
respond(answer.reply());

// GET /catalog/datasets/:id
# assert_eq!(service.dataset(&from, id)?.status(), 200);
respond(service.dataset(&from, id).unwrap_or_else(|refusal| refusal.peer_reply()));
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

- A dataset the requester may not see is left out of every page, and asking for it by id
  gets **the same 404** as a dataset that does not exist: nobody learns what they may not see.
- Nested catalogs come with the first page; their datasets go through the same decision.
- A cursor is an offset into the requester's own visible list, recomputed on every request.
  It grants nothing: a cursor someone else received shows the holder only their own
  datasets. A cursor the service never writes is refused (`catalog.cursor`, 400).
- Filter expressions are not supported: a request with one is refused (`catalog.filter`).

When the consumer's negotiation request arrives, agree to the offer **your catalog** holds
for that consumer, never to the copy the consumer sent:

{% <rust> %}
```rust
# use dataspace::catalog::{AccessService, Catalog, DataService, Dataset, Distribution, Service};
# use dataspace::negotiation::{Pending, State};
# use dataspace::policy::{CatalogOffer, Rule};
# use dataspace::{Ctx, Participant};
# let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
# let weather = Dataset::new(
#     "urn:dataset:weather".parse()?,
#     CatalogOffer::new("urn:offer:weather".parse()?).permit(Rule::new("use")),
#     Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
# );
# let sent = weather.offer(&"urn:offer:weather".parse()?).ok_or("no offer")?;
# let catalog = Catalog::new("urn:catalog:main".parse()?, "did:web:provider.example".parse()?, dsp)
#     .with_dataset(weather);
# let visible = |_: &Participant, _: &Dataset| true;
# let service = Service::new(&catalog, &visible);
# let mut pair = dataspace::testing::Pair::new();
# pair.consumer_requests(sent)?;
# pair.deliver_all()?;
# let negotiation = pair.provider(&pair.provider_pid().ok_or("no negotiation")?)?;
# let Some(Pending::Request(d)) = negotiation.pending() else { unreachable!() };
# let from = Participant::authenticated(pair.consumer_id().clone());
# let ctx = Ctx {
#     now: dataspace::Timestamp::from_unix_millis(1_767_225_660_000),
#     entropy: [7; 32],
#     local: pair.provider_id(),
#     callbacks: &dataspace::callback::https_only,
# };
// `d`: the provider's pending decision on the request, `Pending::Request(d)`
let requested = d.offer();                                         // as the consumer sent it
let offer = service.offer(&from, &requested.id).ok_or("unknown or hidden offer")?;
let step = d.agree(&offer, &ctx)?;
# assert_eq!(step.next().state(), State::Agreed);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

## Reading a catalog

{% <rust> %}
```rust
# use dataspace::catalog::{AccessService, DataService, Dataset, Distribution};
# use dataspace::policy::{CatalogOffer, Rule};
# use dataspace::{CallbackUrl, Ctx, Timestamp};
# let dsp = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
# let published = Catalog::new("urn:catalog:main".parse()?, "did:web:provider.example".parse()?, dsp.clone())
#     .with_dataset(
#         Dataset::new(
#             "urn:dataset:weather".parse()?,
#             CatalogOffer::new("urn:offer:weather".parse()?).permit(Rule::new("use")),
#             Distribution::new("HttpData-PULL", AccessService::Service(dsp.id.clone())),
#         )
#         .titled("Weather, hourly")?,
#     );
# let post = |_url: String, _body: String| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
#     Ok(published.encode().into_bytes())
# };
# let provider_address: CallbackUrl = "https://provider.example/dsp".parse()?;
# let (dataset_id, offer_id) = ("urn:dataset:weather".parse()?, "urn:offer:weather".parse()?);
# let my_id = "did:web:consumer.example".parse()?;
# let ctx = Ctx {
#     now: Timestamp::from_unix_millis(1_767_225_600_000),
#     entropy: [7; 32],
#     local: &my_id,
#     callbacks: &dataspace::callback::https_only,
# };
use dataspace::catalog::{self, Catalog, CatalogRequest, Message};
use dataspace::{negotiation, Limits};

let url = catalog::request_url(&provider_address);              // …/catalog/request
let body = Message::Request(CatalogRequest::new()).encode();
let catalog = Catalog::decode(&post(url, body)?, &Limits::default())?;

for dataset in &catalog.datasets {
    println!("{} {:?}", dataset.id, dataset.metadata.text("dct:title"));
}
let request = catalog
    .negotiation_request(&dataset_id, &offer_id, "https://consumer.example/dsp".parse()?)
    .ok_or("no such offer")?;
let step = negotiation::request(request, &ctx)?;
# assert_eq!(step.next().state(), negotiation::State::Requested);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

`negotiation_request` puts together what the negotiation needs: the offer with its dataset
as target, the provider's participant id and the endpoint of the dataset's data service.
`Catalog::endpoint(&distribution)` resolves an access service on its own.

The decoder refuses what could make two readers see different catalogs: a protocol term in
prefixed form (`dcat:dataset` beside `dataset`), a key in any other namespace, an offer with
a `target`, a dataset without an offer or a distribution, a catalog with `hasPolicy`.

## Versions

Every connector serves its version document, unauthenticated, at
`/.well-known/dspace-version` `[DSP §4.3]`:

{% <rust> %}
```rust
# fn respond_json(body: String) {
#     assert!(body.contains("\"path\":\"/dsp\""));
# }
use dataspace::version::{Auth, ProtocolVersion, VersionDocument};

let doc = VersionDocument::new(
    ProtocolVersion::new("/dsp").with_auth(Auth::new("DCP", "1.0").with_profile("vc20-bssl/jwt")),
);
respond_json(doc.encode());
```
{% </rust> %}

A consumer reads the peer's document and takes a 2025-1 HTTPS entry — or ends the exchange
when there is none:

{% <rust> %}
```rust
# use dataspace::version::{ProtocolVersion, VersionDocument};
# use dataspace::{CallbackUrl, Limits};
# let get = |_url: String| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
#     Ok(VersionDocument::new(ProtocolVersion::new("/dsp")).encode().into_bytes())
# };
# let root: CallbackUrl = "https://provider.example".parse()?;
let peer = VersionDocument::decode(&get(root.join(&[".well-known", "dspace-version"]))?, &Limits::default())?;
let entry = peer.supported().next().ok_or("the peer does not speak 2025-1")?;
let base = entry.base(&root).ok_or("not an absolute path")?;   // never another host
# assert_eq!(base.as_str(), "https://provider.example/dsp");
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

## Refusals

A catalog refusal cites the catalog clauses (`[DSP §5]`, `[DSP §6]`) and renders a
`CatalogError`:

| Code | Status | When |
|---|---|---|
| `catalog.unknown-dataset` | 404 | no dataset with that id |
| `catalog.hidden-dataset` | 404 | the requester may not see it; the peer reads `catalog.unknown-dataset` |
| `catalog.filter` | 400 | the request carries a filter expression |
| `catalog.cursor` | 400 | a continuation token the service does not write |
| `decode.*` | 400, 413 | as for every message ([wire](@/docs/negotiation.md#refusals)) |
