//! The catalog protocol `[DSP §5, §6]`: what a provider offers, and how a consumer reads it.
//!
//! A provider builds one [`Catalog`] and answers every request through a [`Service`], which
//! asks the caller's visibility decision about each dataset for each requester. A consumer
//! decodes the catalog it receives and turns an offer into a
//! [`negotiation::Request`] with
//! [`Catalog::negotiation_request`].
//!
//! ```
//! use dataspace::catalog::{AccessService, Catalog, DataService, Dataset, Distribution};
//! use dataspace::policy::{CatalogOffer, Rule};
//!
//! let service = DataService::new("urn:service:dsp".parse()?, "https://provider.example/dsp".parse()?);
//! let dataset = Dataset::new(
//!     "urn:dataset:weather".parse()?,
//!     CatalogOffer::new("urn:offer:weather".parse()?).permit(Rule::new("use")),
//!     Distribution::new("HttpData-PULL", AccessService::Service(service.id.clone())),
//! )
//! .titled("Weather, hourly")?;
//! let catalog = Catalog::new("urn:catalog:1".parse()?, "did:web:provider.example".parse()?, service)
//!     .with_dataset(dataset);
//!
//! let read = Catalog::decode(catalog.encode().as_bytes(), &Default::default())?;
//! assert_eq!(read, catalog);
//! # Ok::<(), Box<dyn core::error::Error>>(())
//! ```

mod message;
mod service;

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Map, Value};

pub use message::{CatalogError, CatalogRequest, DatasetRequest, Message, dataset_url, request_url};
pub use service::{CatalogPage, Page, Service, Visibility};

use crate::callback::CallbackUrl;
use crate::id::{CatalogId, DatasetId, OfferId, ParticipantId, ServiceId};
use crate::negotiation;
use crate::policy::{CatalogOffer, MessageOffer};
use crate::refusal::{Code, Protocol, Refusal, SpecRef, clause};
use crate::wire::{CONTEXT, Fields, Keys, Limits, is_metadata_key, parse_strict, read, scan};

// ---------------------------------------------------------------------------------------
// Metadata.

/// Dublin Core and DCAT metadata of a catalog, dataset, distribution or data service: every
/// `dct:` or `dcat:` key that is not a term the 2025-1 context defines, such as `dct:title`
/// or `dcat:keyword`, kept as written.
///
/// ```
/// use dataspace::catalog::Metadata;
/// let mut m = Metadata::default();
/// m.insert_text("dct:title", "Weather, hourly")?;
/// m.insert_json("dcat:keyword", r#"["weather", "hourly"]"#)?;
/// assert_eq!(m.text("dct:title"), Some("Weather, hourly"));
/// assert!(m.insert_text("dcat:dataset", "x").is_err());   // a protocol term, not metadata
/// # Ok::<(), dataspace::Refusal>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata(BTreeMap<String, Value>);

impl Metadata {
    /// The value under `key` as text: a JSON string, or the `@value` of a value object.
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            Value::String(s) => Some(s),
            Value::Object(m) => m.get("@value").and_then(Value::as_str),
            _ => None,
        }
    }

    /// The value under `key` as JSON text.
    pub fn json(&self, key: &str) -> Option<String> {
        self.0.get(key).map(ToString::to_string)
    }

    /// The keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Sets `key` to the string `text`.
    ///
    /// # Errors
    ///
    /// `decode.field` when `key` is not a `dct:` or `dcat:` key outside the context's terms.
    pub fn insert_text(&mut self, key: &str, text: impl Into<String>) -> Result<(), Refusal> {
        self.insert(key, Value::String(text.into()))
    }

    /// Sets `key` to the JSON value `json`, such as a list or a value object with a language.
    ///
    /// # Errors
    ///
    /// `decode.field` when `key` is not a `dct:` or `dcat:` key outside the context's terms,
    /// `decode.json` when `json` is not JSON, and `decode.field` when it carries a JSON-LD
    /// keyword or a key that a catalog document refuses.
    pub fn insert_json(&mut self, key: &str, json: &str) -> Result<(), Refusal> {
        let value = parse_strict(json.as_bytes())
            .map_err(|e| Refusal::new(Code::Json, e).within(Protocol::Catalog))?;
        self.insert(key, value)
    }

    fn insert(&mut self, key: &str, value: Value) -> Result<(), Refusal> {
        if !is_metadata_key(key) {
            return Err(Refusal::new(
                Code::Field,
                alloc::format!(
                    "`{key}` is not a `dct:` or `dcat:` metadata key outside the terms of the 2025-1 context"
                ),
            )
            .within(Protocol::Catalog));
        }
        let mut path = String::from("/");
        path.push_str(key);
        scan(&value, &mut path, false, Keys::Metadata).map_err(|r| r.within(Protocol::Catalog))?;
        self.0.insert(key.into(), value);
        Ok(())
    }

    fn read(f: &Fields<'_>) -> Self {
        Self(f.entries().filter(|(k, _)| is_metadata_key(k)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }

    fn write(&self, m: &mut Map<String, Value>) {
        for (k, v) in &self.0 {
            m.insert(k.clone(), v.clone());
        }
    }
}

// ---------------------------------------------------------------------------------------
// Data service, access service, distribution.

/// A `DataService`: an endpoint of the provider, usually its Dataspace Protocol address
/// `[DSP §5.3.1]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataService {
    /// `@id`, which distributions name in `accessService`.
    pub id: ServiceId,
    /// `endpointURL`.
    pub endpoint_url: CallbackUrl,
    /// `endpointDescription`.
    pub endpoint_description: Option<String>,
    /// Dublin Core and DCAT metadata.
    pub metadata: Metadata,
}

impl DataService {
    /// A data service at `endpoint_url`.
    pub fn new(id: ServiceId, endpoint_url: CallbackUrl) -> Self {
        Self { id, endpoint_url, endpoint_description: None, metadata: Metadata::default() }
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("DataService")?;
        let raw = f.string("endpointURL")?;
        Ok(Self {
            id: f.id("@id")?,
            endpoint_url: CallbackUrl::parse(raw).map_err(|e| f.refuse("endpointURL", e))?,
            endpoint_description: f.opt_string("endpointDescription")?.map(String::from),
            metadata: Metadata::read(f),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@id".into(), self.id.as_str().into());
        m.insert("@type".into(), "DataService".into());
        m.insert("endpointURL".into(), self.endpoint_url.as_str().into());
        if let Some(d) = &self.endpoint_description {
            m.insert("endpointDescription".into(), d.as_str().into());
        }
        self.metadata.write(&mut m);
        Value::Object(m)
    }
}

/// Where a distribution is accessed: a data service of the catalog, by id, or one written
/// inline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessService {
    /// The `@id` of a data service the catalog lists.
    Service(ServiceId),
    /// A data service written in the distribution.
    Inline(DataService),
}

/// A `Distribution`: a format a dataset is available in and the service to get it from
/// `[DSP §5.3.2]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distribution {
    /// `format`, for example `HttpData-PULL`: the transfer request names it.
    pub format: String,
    /// `accessService`.
    pub access_service: AccessService,
    /// Offers that hold for this distribution only (`hasPolicy`).
    pub offers: Vec<CatalogOffer>,
    /// Dublin Core and DCAT metadata.
    pub metadata: Metadata,
}

impl Distribution {
    /// A distribution in `format` through `access_service`.
    pub fn new(format: impl Into<String>, access_service: AccessService) -> Self {
        Self { format: format.into(), access_service, offers: Vec::new(), metadata: Metadata::default() }
    }

    /// Adds an offer that holds for this distribution.
    #[must_use]
    pub fn with_offer(mut self, offer: CatalogOffer) -> Self {
        self.offers.push(offer);
        self
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        if f.get("@type").is_some() {
            f.type_is("Distribution")?;
        }
        let format = f.string("format")?;
        if format.is_empty() {
            return Err(f.refuse("format", "must not be empty"));
        }
        let access_service = match f.get("accessService") {
            Some(Value::String(_)) => AccessService::Service(f.id("accessService")?),
            Some(_) => AccessService::Inline(DataService::from_json(&f.object("accessService")?)?),
            None => return Err(f.refuse("accessService", "is missing")),
        };
        Ok(Self {
            format: format.into(),
            access_service,
            offers: list(f, "hasPolicy", CatalogOffer::from_json)?,
            metadata: Metadata::read(f),
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@type".into(), "Distribution".into());
        m.insert("format".into(), self.format.as_str().into());
        let access = match &self.access_service {
            AccessService::Service(id) => id.as_str().into(),
            AccessService::Inline(s) => s.to_json(),
        };
        m.insert("accessService".into(), access);
        put(&mut m, "hasPolicy", &self.offers, CatalogOffer::to_json);
        self.metadata.write(&mut m);
        Value::Object(m)
    }
}

// ---------------------------------------------------------------------------------------
// Dataset.

/// A `Dataset`: data a provider offers, under at least one offer, in at least one
/// distribution `[DSP §5.3.2]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dataset {
    /// `@id`: the `target` of every agreement for it.
    pub id: DatasetId,
    /// `hasPolicy`: at least one.
    pub offers: Vec<CatalogOffer>,
    /// `distribution`: at least one.
    pub distributions: Vec<Distribution>,
    /// Dublin Core and DCAT metadata.
    pub metadata: Metadata,
}

impl Dataset {
    /// A dataset with its first offer and distribution.
    pub fn new(id: DatasetId, offer: CatalogOffer, distribution: Distribution) -> Self {
        Self {
            id,
            offers: alloc::vec![offer],
            distributions: alloc::vec![distribution],
            metadata: Metadata::default(),
        }
    }

    /// Adds an offer.
    #[must_use]
    pub fn with_offer(mut self, offer: CatalogOffer) -> Self {
        self.offers.push(offer);
        self
    }

    /// Adds a distribution.
    #[must_use]
    pub fn with_distribution(mut self, distribution: Distribution) -> Self {
        self.distributions.push(distribution);
        self
    }

    /// Sets `dct:title`.
    ///
    /// # Errors
    ///
    /// None in practice: `dct:title` is a metadata key. The signature is that of
    /// [`Metadata::insert_text`].
    pub fn titled(mut self, title: impl Into<String>) -> Result<Self, Refusal> {
        self.metadata.insert_text("dct:title", title)?;
        Ok(self)
    }

    /// Sets `dct:description`.
    ///
    /// # Errors
    ///
    /// As [`Dataset::titled`].
    pub fn described(mut self, description: impl Into<String>) -> Result<Self, Refusal> {
        self.metadata.insert_text("dct:description", description)?;
        Ok(self)
    }

    /// The offer with `id`, as the negotiation sends it: with this dataset as its target.
    pub fn offer(&self, id: &OfferId) -> Option<MessageOffer> {
        self.offers
            .iter()
            .chain(self.distributions.iter().flat_map(|d| &d.offers))
            .find(|o| &o.id == id)
            .map(|o| o.for_dataset(&self.id))
    }

    /// Reads the answer to a dataset request.
    ///
    /// # Errors
    ///
    /// As [`Catalog::decode`], citing `[DSP §5.3.2]`.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let (value, spec) = read(
            body,
            *limits,
            Protocol::Catalog,
            |t| (t == "Dataset").then_some(clause::DATASET),
            Keys::Metadata,
        )?;
        let Value::Object(map) = &value else {
            return Err(Refusal::new(Code::Json, "the body is not a JSON object").within(Protocol::Catalog));
        };
        Self::from_json(&Fields::root(map, spec)).map_err(|r| r.within(Protocol::Catalog))
    }

    /// The dataset as a document of its own, with `@context`: the answer to a dataset
    /// request.
    pub fn encode(&self) -> String {
        with_context(self.to_json()).to_string()
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        let f = &f.citing(clause::DATASET);
        f.type_is("Dataset")?;
        let offers = list(f, "hasPolicy", CatalogOffer::from_json)?;
        if offers.is_empty() {
            return Err(f.refuse("hasPolicy", "must list at least one offer"));
        }
        let distributions = list(f, "distribution", Distribution::from_json)?;
        if distributions.is_empty() {
            return Err(f.refuse("distribution", "must list at least one distribution"));
        }
        Ok(Self { id: f.id("@id")?, offers, distributions, metadata: Metadata::read(f) })
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@id".into(), self.id.as_str().into());
        m.insert("@type".into(), "Dataset".into());
        put(&mut m, "hasPolicy", &self.offers, CatalogOffer::to_json);
        put(&mut m, "distribution", &self.distributions, Distribution::to_json);
        self.metadata.write(&mut m);
        Value::Object(m)
    }
}

// ---------------------------------------------------------------------------------------
// Catalog.

/// A `Catalog`: the provider's data services, datasets and nested catalogs `[DSP §5.3.1]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    /// `@id`.
    pub id: CatalogId,
    /// `participantId`: the provider. Required on the root catalog, optional on a nested one.
    pub participant_id: Option<ParticipantId>,
    /// `service`. [`Catalog::new`] starts with one; a decoded catalog has those it lists.
    pub services: Vec<DataService>,
    /// `dataset`.
    pub datasets: Vec<Dataset>,
    /// `catalog`: nested catalogs.
    pub catalogs: Vec<Catalog>,
    /// `distribution`: how the catalog itself is distributed.
    pub distributions: Vec<Distribution>,
    /// Dublin Core and DCAT metadata.
    pub metadata: Metadata,
}

impl Catalog {
    /// A root catalog of `participant` with its first data service.
    pub fn new(id: CatalogId, participant: ParticipantId, service: DataService) -> Self {
        Self {
            id,
            participant_id: Some(participant),
            services: alloc::vec![service],
            datasets: Vec::new(),
            catalogs: Vec::new(),
            distributions: Vec::new(),
            metadata: Metadata::default(),
        }
    }

    /// Adds a dataset.
    #[must_use]
    pub fn with_dataset(mut self, dataset: Dataset) -> Self {
        self.datasets.push(dataset);
        self
    }

    /// Adds a nested catalog.
    #[must_use]
    pub fn with_catalog(mut self, catalog: Catalog) -> Self {
        self.catalogs.push(catalog);
        self
    }

    /// Adds a data service.
    #[must_use]
    pub fn with_service(mut self, service: DataService) -> Self {
        self.services.push(service);
        self
    }

    /// Reads a catalog: the answer to a catalog request.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] with a `decode.*` code — the checks of every message
    /// ([`wire`](crate::wire)), with `dct:` and `dcat:` metadata admitted — and
    /// `decode.field` for a root catalog without `participantId`, a catalog with `hasPolicy`,
    /// a dataset without an offer or a distribution, an offer with a `target`, a
    /// distribution without `format` or `accessService`, a data service without
    /// `endpointURL`.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let (value, spec) = read(
            body,
            *limits,
            Protocol::Catalog,
            |t| (t == "Catalog").then_some(clause::CATALOG),
            Keys::Metadata,
        )?;
        let Value::Object(map) = &value else {
            return Err(Refusal::new(Code::Json, "the body is not a JSON object").within(Protocol::Catalog));
        };
        let f = Fields::root(map, spec);
        if f.get("participantId").is_none() {
            return Err(f
                .refuse("participantId", "is missing: the root catalog names its provider")
                .within(Protocol::Catalog));
        }
        Self::from_json(&f).map_err(|r| r.within(Protocol::Catalog))
    }

    /// The catalog as a document, with `@context`.
    pub fn encode(&self) -> String {
        with_context(self.to_json()).to_string()
    }

    /// The dataset with `id`, here or in a nested catalog.
    pub fn dataset(&self, id: &DatasetId) -> Option<&Dataset> {
        self.datasets
            .iter()
            .find(|d| &d.id == id)
            .or_else(|| self.catalogs.iter().find_map(|c| c.dataset(id)))
    }

    /// The endpoint of `distribution`'s access service: its inline data service, or the data
    /// service of this catalog (or a nested one) it names.
    pub fn endpoint<'a>(&'a self, distribution: &'a Distribution) -> Option<&'a CallbackUrl> {
        match &distribution.access_service {
            AccessService::Inline(s) => Some(&s.endpoint_url),
            AccessService::Service(id) => self.service(id).map(|s| &s.endpoint_url),
        }
    }

    fn service(&self, id: &ServiceId) -> Option<&DataService> {
        self.services
            .iter()
            .find(|s| &s.id == id)
            .or_else(|| self.catalogs.iter().find_map(|c| c.service(id)))
    }

    /// The negotiation request for offer `offer` of dataset `dataset`: the offer targeting
    /// the dataset, the provider's participant id and the endpoint of the dataset's first
    /// distribution that resolves — or of the catalog's first data service.
    ///
    /// `None` when the catalog names no participant, the dataset or offer does not exist, or
    /// no endpoint resolves.
    pub fn negotiation_request(
        &self,
        dataset: &DatasetId,
        offer: &OfferId,
        callback: CallbackUrl,
    ) -> Option<negotiation::Request> {
        let d = self.dataset(dataset)?;
        let provider_address = d
            .distributions
            .iter()
            .find_map(|dist| self.endpoint(dist))
            .or_else(|| self.services.first().map(|s| &s.endpoint_url))?
            .clone();
        Some(negotiation::Request {
            offer: d.offer(offer)?,
            provider: self.participant_id.clone()?,
            provider_address,
            callback,
        })
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("Catalog")?;
        if f.get("hasPolicy").is_some() {
            return Err(f.refuse("hasPolicy", "must not be set on a catalog: offers belong to its datasets"));
        }
        Ok(Self {
            id: f.id("@id")?,
            participant_id: f.opt_id("participantId")?,
            services: list(f, "service", DataService::from_json)?,
            datasets: list(f, "dataset", Dataset::from_json)?,
            catalogs: list(f, "catalog", Self::from_json)?,
            distributions: list(f, "distribution", Distribution::from_json)?,
            metadata: Metadata::read(f),
        })
    }

    pub(crate) fn to_json(&self) -> Value {
        self.to_json_with(&self.datasets, &self.catalogs.iter().map(Self::to_json).collect::<Vec<_>>())
    }

    /// The catalog with other datasets and nested catalogs: what one requester sees.
    pub(crate) fn to_json_with(&self, datasets: &[Dataset], catalogs: &[Value]) -> Value {
        let mut m = Map::new();
        m.insert("@id".into(), self.id.as_str().into());
        m.insert("@type".into(), "Catalog".into());
        if let Some(p) = &self.participant_id {
            m.insert("participantId".into(), p.as_str().into());
        }
        put(&mut m, "service", &self.services, DataService::to_json);
        put(&mut m, "dataset", datasets, Dataset::to_json);
        if !catalogs.is_empty() {
            m.insert("catalog".into(), Value::Array(catalogs.to_vec()));
        }
        put(&mut m, "distribution", &self.distributions, Distribution::to_json);
        self.metadata.write(&mut m);
        Value::Object(m)
    }
}

// ---------------------------------------------------------------------------------------
// Helpers.

fn list<T>(
    f: &Fields<'_>,
    key: &str,
    read: fn(&Fields<'_>) -> Result<T, Refusal>,
) -> Result<Vec<T>, Refusal> {
    let Some(items) = f.array(key)? else {
        return Ok(Vec::new());
    };
    items.iter().enumerate().map(|(i, v)| read(&f.object_at(&alloc::format!("{key}/{i}"), v)?)).collect()
}

fn put<T>(m: &mut Map<String, Value>, key: &str, items: &[T], write: fn(&T) -> Value) {
    if !items.is_empty() {
        m.insert(key.into(), Value::Array(items.iter().map(write).collect()));
    }
}

pub(crate) fn with_context(value: Value) -> Value {
    let Value::Object(mut m) = value else {
        return value;
    };
    m.insert("@context".into(), Value::Array(alloc::vec![CONTEXT.into()]));
    Value::Object(m)
}

/// The clause of a catalog protocol message or document.
pub(crate) fn spec_of(ty: &str) -> Option<SpecRef> {
    Some(match ty {
        "CatalogRequestMessage" => clause::CATALOG_REQUEST,
        "DatasetRequestMessage" => clause::DATASET_REQUEST,
        "CatalogError" => clause::CATALOG_ERROR,
        _ => return None,
    })
}
