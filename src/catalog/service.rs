//! The provider's side: every catalog, page and dataset answer through one visibility
//! decision.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::Value;

use super::{Catalog, CatalogRequest, Dataset, with_context};
use crate::id::OfferId;
use crate::participant::Participant;
use crate::policy::MessageOffer;
use crate::refusal::{Code, Protocol, Refusal, Reply};

/// Who may see which dataset: the caller's decision, asked for every dataset of every answer.
pub type Visibility<'a> = &'a dyn Fn(&Participant, &Dataset) -> bool;

/// A provider's catalog with its visibility decision. Every answer — the catalog, each page,
/// a dataset, an offer — is computed for its requester from that one decision; a dataset the
/// requester may not see is answered exactly as one that does not exist `[DSP §6.2.2]`.
///
/// ```
/// # use dataspace::catalog::{AccessService, Catalog, CatalogRequest, DataService, Dataset, Distribution, Page, Service};
/// # use dataspace::policy::{CatalogOffer, Rule};
/// # use dataspace::Participant;
/// # let s = DataService::new("urn:s".parse()?, "https://p.example/dsp".parse()?);
/// # let d = Dataset::new("urn:d".parse()?, CatalogOffer::new("urn:o".parse()?).permit(Rule::new("use")),
/// #     Distribution::new("HttpData-PULL", AccessService::Service(s.id.clone())));
/// # let catalog = Catalog::new("urn:c".parse()?, "did:web:p.example".parse()?, s).with_dataset(d);
/// # let from = Participant::authenticated("did:web:c.example".parse()?);
/// let visible = |who: &Participant, _: &Dataset| who.id().as_str().ends_with(".example");
/// let service = Service::new(&catalog, &visible);
///
/// let page = service.catalog(&from, &CatalogRequest::new(), Page::of(50))?;
/// assert_eq!(page.reply().status(), 200);
/// assert_eq!(service.dataset(&from, "urn:d")?.status(), 200);
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
pub struct Service<'a> {
    catalog: &'a Catalog,
    visible: Visibility<'a>,
}

impl core::fmt::Debug for Service<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Service").field("catalog", &self.catalog.id).finish_non_exhaustive()
    }
}

/// Which page of the catalog's datasets to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page<'a> {
    size: Option<usize>,
    after: Option<&'a str>,
}

impl<'a> Page<'a> {
    /// Every visible dataset in one answer.
    pub const fn all() -> Self {
        Self { size: None, after: None }
    }

    /// At most `size` datasets (at least one).
    pub const fn of(size: usize) -> Self {
        Self { size: Some(if size == 0 { 1 } else { size }), after: None }
    }

    /// The page a cursor from [`CatalogPage::next`] or [`CatalogPage::previous`] names: the
    /// `continuationToken` query parameter of the request.
    #[must_use]
    pub const fn after(mut self, cursor: &'a str) -> Self {
        self.after = Some(cursor);
        self
    }
}

/// One answer to a catalog request, with the cursors of its neighbours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPage {
    body: String,
    next: Option<String>,
    previous: Option<String>,
}

impl CatalogPage {
    /// `200` with the catalog as the requester sees it.
    pub fn reply(&self) -> Reply {
        Reply::new(200, self.body.clone())
    }

    /// The cursor of the next page, if there is one.
    pub fn next(&self) -> Option<&str> {
        self.next.as_deref()
    }

    /// The cursor of the previous page, if there is one.
    pub fn previous(&self) -> Option<&str> {
        self.previous.as_deref()
    }

    /// The `Link` header value `[DSP §6.3.1]` for `url`, the address the request was sent to
    /// without query: `<url?continuationToken=…>; rel="next"`, and `previous` likewise.
    /// `None` on a page without neighbours.
    pub fn link(&self, url: &str) -> Option<String> {
        let links: Vec<String> = [("previous", &self.previous), ("next", &self.next)]
            .into_iter()
            .filter_map(|(rel, c)| {
                c.as_ref().map(|c| format!("<{url}?continuationToken={c}>; rel=\"{rel}\""))
            })
            .collect();
        (!links.is_empty()).then(|| links.join(", "))
    }
}

impl<'a> Service<'a> {
    /// `catalog` answered through `visible`.
    pub fn new(catalog: &'a Catalog, visible: Visibility<'a>) -> Self {
        Self { catalog, visible }
    }

    /// The answer to a catalog request `[DSP §6.2.1]`: the catalog with the page of the
    /// datasets `from` may see; nested catalogs, filtered alike, come with the first page.
    ///
    /// # Errors
    ///
    /// `catalog.filter` (400) for a request with a filter expression; `catalog.cursor` (400)
    /// for a cursor this service does not issue.
    pub fn catalog(
        &self,
        from: &Participant,
        request: &CatalogRequest,
        page: Page<'_>,
    ) -> Result<CatalogPage, Refusal> {
        if !request.filter.is_empty() {
            return Err(Refusal::new(
                Code::Filter,
                format!("the request carries {} filter expressions", request.filter.len()),
            )
            .within(Protocol::Catalog));
        }
        let offset = match page.after {
            None => 0,
            Some(cursor) => parse_cursor(cursor).ok_or_else(|| {
                Refusal::new(Code::Cursor, format!("`{cursor}` is not a cursor of this catalog"))
                    .within(Protocol::Catalog)
            })?,
        };
        let visible: Vec<Dataset> = self.visible_of(self.catalog, from);
        let start = offset.min(visible.len());
        let end = page.size.map_or(visible.len(), |s| start.saturating_add(s).min(visible.len()));
        let nested: Vec<Value> = if offset == 0 {
            self.catalog.catalogs.iter().map(|c| self.nested(c, from)).collect()
        } else {
            Vec::new()
        };
        let body =
            with_context(self.catalog.to_json_with(visible.get(start..end).unwrap_or_default(), &nested))
                .to_string();
        let next = (end < visible.len()).then(|| cursor(end));
        let previous = match page.size {
            Some(size) if offset > 0 => Some(cursor(offset.saturating_sub(size).min(visible.len()))),
            _ => None,
        };
        Ok(CatalogPage { body, next, previous })
    }

    /// The answer to a dataset request `[DSP §6.2.2]`: `200` with the dataset.
    ///
    /// # Errors
    ///
    /// `catalog.unknown-dataset` (404) when there is no dataset `id`, here or in a nested
    /// catalog; `catalog.hidden-dataset` when `from` may not see it, which the peer reads as
    /// `catalog.unknown-dataset`.
    pub fn dataset(&self, from: &Participant, id: &str) -> Result<Reply, Refusal> {
        let found = id.parse().ok().and_then(|id| self.catalog.dataset(&id));
        match found {
            Some(d) if (self.visible)(from, d) => Ok(Reply::new(200, d.encode())),
            Some(_) => Err(Refusal::new(
                Code::HiddenDataset,
                format!("`{id}` is not visible to `{}`", from.id().as_str()),
            )
            .within(Protocol::Catalog)),
            None => {
                Err(Refusal::new(Code::UnknownDataset, format!("no dataset `{id}`"))
                    .within(Protocol::Catalog))
            }
        }
    }

    /// The offer `id` of a dataset `from` may see, as a negotiation sends it: what
    /// [`RequestDecision::agree`](crate::negotiation::RequestDecision::agree) compares the
    /// consumer's offer with. `None` for an unknown offer and for one of an invisible dataset.
    pub fn offer(&self, from: &Participant, id: &OfferId) -> Option<MessageOffer> {
        self.offer_in(self.catalog, from, id)
    }

    fn offer_in(&self, catalog: &Catalog, from: &Participant, id: &OfferId) -> Option<MessageOffer> {
        catalog
            .datasets
            .iter()
            .filter(|d| (self.visible)(from, d))
            .find_map(|d| d.offer(id))
            .or_else(|| catalog.catalogs.iter().find_map(|c| self.offer_in(c, from, id)))
    }

    fn visible_of(&self, catalog: &Catalog, from: &Participant) -> Vec<Dataset> {
        catalog.datasets.iter().filter(|d| (self.visible)(from, d)).cloned().collect()
    }

    fn nested(&self, catalog: &Catalog, from: &Participant) -> Value {
        let catalogs: Vec<Value> = catalog.catalogs.iter().map(|c| self.nested(c, from)).collect();
        catalog.to_json_with(&self.visible_of(catalog, from), &catalogs)
    }
}

fn cursor(offset: usize) -> String {
    let mut c = String::from("c");
    c.push_str(&offset.to_string());
    c
}

/// `c` and a decimal offset without leading zeros: exactly what [`cursor`] writes.
fn parse_cursor(raw: &str) -> Option<usize> {
    let digits = raw.strip_prefix('c')?;
    if digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_round_trip_and_nothing_else_parses() {
        for n in [0, 1, 10, 12345] {
            assert_eq!(parse_cursor(&cursor(n)), Some(n));
        }
        for bad in ["", "c", "c01", "c-1", "c+1", "d1", "c1 ", "c99999999999999999999999"] {
            assert_eq!(parse_cursor(bad), None, "{bad}");
        }
    }
}
