//! Catalog protocol messages in the compact JSON-LD form of the 2025-1 context.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Map, Value};

use super::spec_of;
use crate::callback::CallbackUrl;
use crate::id::DatasetId;
use crate::refusal::{Code, Protocol, Refusal};
use crate::wire::{CONTEXT, Fields, Keys, Limits, read};

/// A catalog protocol message, or the error body.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Message {
    /// `CatalogRequestMessage`, consumer → provider `[DSP §5.2.1]`.
    Request(CatalogRequest),
    /// `DatasetRequestMessage`, consumer → provider `[DSP §5.2.2]`.
    DatasetRequest(DatasetRequest),
    /// `CatalogError` `[DSP §5.3.3]`.
    Error(CatalogError),
}

/// `CatalogRequestMessage`: a consumer asks for the catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogRequest {
    /// `filter`: the filter expressions, each as JSON text. The provider in this crate
    /// supports none and refuses a request with any (`catalog.filter`).
    pub filter: Vec<String>,
}

impl CatalogRequest {
    /// A request without a filter.
    pub fn new() -> Self {
        Self::default()
    }
}

/// `DatasetRequestMessage`: a consumer asks for one dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetRequest {
    /// `dataset`: the dataset's id.
    pub dataset: DatasetId,
}

/// `CatalogError`: the refusal of a catalog request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    /// `code`, as the provider chose it.
    pub code: Option<String>,
    /// `reason`.
    pub reason: Vec<String>,
}

impl Message {
    /// Reads one body as a catalog protocol message ([`wire`](crate::wire) lists what it
    /// refuses).
    ///
    /// # Errors
    ///
    /// A [`Refusal`] with a `decode.*` code, the path of the offending field and the clause
    /// that requires it.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let (value, spec) = read(body, *limits, Protocol::Catalog, spec_of, Keys::Strict)?;
        let Value::Object(map) = &value else {
            return Err(Refusal::new(Code::Json, "the body is not a JSON object").within(Protocol::Catalog));
        };
        let f = Fields::root(map, spec);
        let ty = map.get("@type").and_then(Value::as_str).unwrap_or_default();
        Ok(match ty {
            "CatalogRequestMessage" => Self::Request(CatalogRequest {
                filter: f
                    .array("filter")
                    .map_err(|r| r.within(Protocol::Catalog))?
                    .map(|items| items.iter().map(ToString::to_string).collect())
                    .unwrap_or_default(),
            }),
            "DatasetRequestMessage" => Self::DatasetRequest(DatasetRequest {
                dataset: f.id("dataset").map_err(|r| r.within(Protocol::Catalog))?,
            }),
            _ => Self::Error(CatalogError {
                code: f.opt_string("code").map_err(|r| r.within(Protocol::Catalog))?.map(String::from),
                reason: f.reasons("reason").map_err(|r| r.within(Protocol::Catalog))?,
            }),
        })
    }

    /// The compact JSON-LD body.
    pub fn encode(&self) -> String {
        let mut m = Map::new();
        m.insert("@context".into(), Value::Array(alloc::vec![CONTEXT.into()]));
        m.insert("@type".into(), self.type_term().into());
        match self {
            Self::Request(r) => {
                let filter = r
                    .filter
                    .iter()
                    .map(|f| serde_json::from_str(f).unwrap_or_else(|_| Value::String(f.clone())))
                    .collect();
                m.insert("filter".into(), Value::Array(filter));
            }
            Self::DatasetRequest(r) => {
                m.insert("dataset".into(), r.dataset.as_str().into());
            }
            Self::Error(e) => {
                if let Some(code) = &e.code {
                    m.insert("code".into(), code.as_str().into());
                }
                if !e.reason.is_empty() {
                    m.insert(
                        "reason".into(),
                        Value::Array(e.reason.iter().map(|r| r.as_str().into()).collect()),
                    );
                }
            }
        }
        Value::Object(m).to_string()
    }

    /// The `@type` term.
    pub const fn type_term(&self) -> &'static str {
        match self {
            Self::Request(_) => "CatalogRequestMessage",
            Self::DatasetRequest(_) => "DatasetRequestMessage",
            Self::Error(_) => "CatalogError",
        }
    }
}

/// Where a consumer posts a [`CatalogRequest`]: `<base>/catalog/request` `[DSP §6.2.1]`.
pub fn request_url(base: &CallbackUrl) -> String {
    base.join(&["catalog", "request"])
}

/// Where a consumer gets one dataset: `<base>/catalog/datasets/<id>` `[DSP §6.2.2]`.
pub fn dataset_url(base: &CallbackUrl, dataset: &DatasetId) -> String {
    base.join(&["catalog", "datasets", dataset.as_str()])
}
