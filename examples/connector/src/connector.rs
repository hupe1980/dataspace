//! The connector: what a caller of `dataspace` adds around the crate's pure steps.
//!
//! - **Identity**: a bearer token per peer stands in for your dataspace's identity layer.
//! - **Storage**: snapshots in memory, written with compare-and-swap on the revision.
//! - **Sending**: every committed outbound message is sent, with retries, until the peer
//!   acknowledges it; an acknowledgement goes back through `receive`.
//! - **Deciding**: [`Policy`] says what to do when a decision is pending.
//!
//! Everything protocol-shaped — what a message means, which transitions exist, what to refuse
//! and with which status — comes from the crate.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dataspace::catalog::{self, Catalog, Dataset, Page};
use dataspace::id::ParticipantId;
use dataspace::negotiation::{self, Negotiation};
use dataspace::policy::{MessageOffer, Rule};
use dataspace::transfer::{self, DataAddress, Transfer};
use dataspace::version::{ProtocolVersion, VersionDocument};
use dataspace::{
    CallbackUrl, Ctx, Limits, Lookup, Participant, Reason, Refusal, Reply, Role, Secret, Timestamp,
};
use serde_json::{Value, json};

/// How long to wait before acting on a decision, and between retries: the peer acts on our
/// reply only once it has it.
const PAUSE: Duration = Duration::from_millis(300);
/// How often to send a message before giving up on the peer.
const ATTEMPTS: u32 = 20;

/// Who this connector is and whom it trusts.
pub struct Config {
    /// This connector's participant id: the assigner of the agreements it issues.
    pub id: ParticipantId,
    /// Its public protocol address, e.g. `https://connector.example/dsp`.
    pub base: CallbackUrl,
    /// Each peer's participant id and the bearer token it shares with this connector.
    pub peers: Vec<(ParticipantId, String)>,
    /// Admit callback addresses on plain HTTP (a local test peer such as the TCK).
    pub allow_http: bool,
}

/// What a party does when a decision is pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Provider: offer the catalog's offer (a counter-offer to a request).
    Offer,
    /// Provider: agree to the catalog's offer.
    Agree,
    /// Provider: finalize a verified agreement.
    Finalize,
    /// Consumer: accept the provider's offer.
    Accept,
    /// Consumer: answer the provider's offer with the same offer as a request.
    Counter,
    /// Consumer: verify the agreement.
    Verify,
    /// Provider: start a transfer.
    Start,
    /// Suspend a started transfer.
    Suspend,
    /// Provider: start a suspended transfer again.
    Resume,
    /// Complete a transfer.
    Complete,
    /// End a negotiation or a transfer.
    Terminate,
}

/// What just happened to a process.
#[derive(Debug, Clone, Copy)]
pub enum Event<T> {
    /// A message from the peer moved it.
    Received(T),
    /// The peer's acknowledgement told us its process id.
    Acknowledged,
}

/// What to do next: the acts to take, one after another, or nothing.
pub trait Policy: Send + Sync {
    /// After a negotiation changed.
    fn negotiation(&self, c: &Connector, n: &Negotiation, event: Event<negotiation::Transition>) -> Vec<Act>;
    /// After a transfer changed.
    fn transfer(&self, c: &Connector, t: &Transfer, event: Event<transfer::Transition>) -> Vec<Act>;

    /// A consumer's FINALIZED negotiation for an agreement this connector does not hold:
    /// one negotiated elsewhere, to import. `None` refuses the transfer.
    fn unknown_agreement(
        &self,
        _local: &ParticipantId,
        _provider: &str,
        _address: &str,
        _id: &str,
    ) -> Option<Negotiation> {
        None
    }
}

/// The policy of a connector that trades what its catalog offers: a provider agrees to its own
/// offers and starts every transfer under them; a consumer accepts and verifies.
pub struct Trade;

impl Policy for Trade {
    fn negotiation(&self, c: &Connector, n: &Negotiation, event: Event<negotiation::Transition>) -> Vec<Act> {
        use negotiation::{Cause, MessageKind as K};
        let Event::Received(t) = event else { return vec![] };
        match (n.role(), t.cause) {
            (Role::Provider, Cause::Received(K::Request)) if c.catalog_offer(n).is_some() => vec![Act::Agree],
            (Role::Provider, Cause::Received(K::Request)) => vec![Act::Terminate],
            (Role::Provider, Cause::Received(K::Accepted)) => vec![Act::Agree],
            (Role::Provider, Cause::Received(K::Verification)) => vec![Act::Finalize],
            (Role::Consumer, Cause::Received(K::Offer)) => vec![Act::Accept],
            (Role::Consumer, Cause::Received(K::Agreement)) => vec![Act::Verify],
            _ => vec![],
        }
    }

    fn transfer(&self, _: &Connector, t: &Transfer, event: Event<transfer::Transition>) -> Vec<Act> {
        match (t.role(), event) {
            (Role::Provider, Event::Received(tr)) if tr.from.is_none() => vec![Act::Start],
            _ => vec![],
        }
    }
}

/// An HTTP response.
pub struct Response {
    pub status: u16,
    pub body: String,
    pub link: Option<String>,
}

impl Response {
    fn json(status: u16, body: impl Into<String>) -> Self {
        Self { status, body: body.into(), link: None }
    }

    fn empty(status: u16) -> Self {
        Self::json(status, "")
    }
}

impl From<&Reply> for Response {
    fn from(reply: &Reply) -> Self {
        Self::json(reply.status(), reply.body())
    }
}

/// A refusal: logged in full, answered with what the peer may read.
fn refused(refusal: &Refusal) -> Response {
    eprintln!("  refused: {refusal}");
    Response::from(&refusal.peer_reply())
}

/// Snapshots by local process id, each with its revision.
#[derive(Default)]
struct Store(Mutex<BTreeMap<String, (u64, String)>>);

impl Store {
    fn get(&self, pid: &str) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(pid).map(|(_, s)| s.clone())
    }

    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).values().map(|(_, s)| s.clone()).collect()
    }

    /// Writes revision `n` only over revision `n - 1`: of two steps computed from the same
    /// stored value, the second fails.
    fn put(&self, pid: &str, revision: u64, snapshot: String) -> Result<(), u64> {
        let mut rows = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let stored = rows.get(pid).map_or(0, |(r, _)| *r);
        if revision != stored + 1 {
            return Err(stored);
        }
        rows.insert(pid.into(), (revision, snapshot));
        Ok(())
    }
}

/// A Dataspace Protocol connector in both roles.
pub struct Connector {
    config: Config,
    catalog: Catalog,
    policy: Box<dyn Policy>,
    negotiations: Store,
    transfers: Store,
    http: ureq::Agent,
}

impl Connector {
    pub fn new(config: Config, catalog: Catalog, policy: Box<dyn Policy>) -> Arc<Self> {
        let http = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        Arc::new(Self {
            config,
            catalog,
            policy,
            negotiations: Store::default(),
            transfers: Store::default(),
            http,
        })
    }

    pub fn id(&self) -> &ParticipantId {
        &self.config.id
    }

    /// Stores a negotiation that did not come from a step: an agreement made elsewhere.
    pub fn import(&self, n: &Negotiation) {
        if let Some(pid) = n.local_pid() {
            let _ = self.negotiations.put(pid, n.revision(), n.to_snapshot());
        }
    }

    // ---- the caller's part of a step: time, randomness, the callback policy ----

    fn with_ctx<T>(&self, f: impl FnOnce(&Ctx<'_>) -> T) -> T {
        fn any(_: &CallbackUrl) -> bool {
            true
        }
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let mut entropy = [0u8; 32];
        getrandom::fill(&mut entropy).expect("the operating system's random source");
        let ctx = Ctx {
            now: Timestamp::from_unix_millis(i64::try_from(millis).unwrap_or(i64::MAX)),
            entropy,
            local: &self.config.id,
            callbacks: if self.config.allow_http { &any } else { &dataspace::callback::https_only },
        };
        f(&ctx)
    }

    // ---- HTTP ----

    /// Answers one protocol request. `path` is relative to the protocol base, without the
    /// query; `auth` is the `Authorization` header.
    pub fn protocol(
        self: &Arc<Self>,
        method: &str,
        path: &str,
        query: &str,
        auth: Option<&str>,
        body: &[u8],
    ) -> Response {
        let segments: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(decode).collect();
        let s: Vec<&str> = segments.iter().map(String::as_str).collect();
        let Some(from) = auth.and_then(|a| self.authenticate(a)) else {
            return Response::empty(401);
        };
        match (method, s.as_slice()) {
            ("POST", ["catalog", "request"]) => self.catalog_request(&from, query, body),
            ("GET", ["catalog", "datasets", id]) => match self.catalog_service().dataset(&from, id) {
                Ok(reply) => Response::from(&reply),
                Err(r) => refused(&r),
            },
            ("POST", ["negotiations", "request"]) => {
                self.negotiation_message(&from, None, Role::Provider, body)
            }
            ("POST", ["negotiations", "offers"]) => {
                self.negotiation_message(&from, None, Role::Consumer, body)
            }
            ("POST", ["negotiations", pid, ..]) => {
                self.negotiation_message(&from, Some(pid), Role::Provider, body)
            }
            ("GET", ["negotiations", pid]) => {
                let current = self.negotiation(pid);
                match negotiation::query(current.as_ref(), &from) {
                    Ok(reply) => Response::from(&reply),
                    Err(r) => refused(&r),
                }
            }
            ("POST", ["transfers", "request"]) => self.transfer_message(&from, None, body),
            ("POST", ["transfers", pid, _]) => self.transfer_message(&from, Some(pid), body),
            ("GET", ["transfers", pid]) => {
                let current = self.transfer(pid);
                match transfer::query(current.as_ref(), &from) {
                    Ok(reply) => Response::from(&reply),
                    Err(r) => refused(&r),
                }
            }
            _ => Response::empty(404),
        }
    }

    /// The management API, for this connector's own operator: start a negotiation or a
    /// transfer, list what is stored. `path` is relative to `/api`. Bind it where only the
    /// operator reaches it.
    pub fn api(self: &Arc<Self>, method: &str, path: &str, body: &[u8]) -> Response {
        match (method, path.trim_end_matches('/')) {
            ("POST", "/negotiations") => self.start_negotiation(body),
            ("POST", "/transfers") => self.start_transfer(body),
            ("GET", "/negotiations") => Self::list(&self.negotiations),
            ("GET", "/transfers") => Self::list(&self.transfers),
            _ => Response::empty(404),
        }
    }

    /// The version document, at `/.well-known/dspace-version` on the host.
    pub fn version_document(&self) -> Response {
        let path =
            self.config.base.as_str().splitn(4, '/').nth(3).map_or_else(String::new, |p| format!("/{p}"));
        Response::json(200, VersionDocument::new(ProtocolVersion::new(path)).encode())
    }

    /// `Authorization: Bearer <token>` → the peer that shares the token.
    fn authenticate(&self, header: &str) -> Option<Participant> {
        let token = header.strip_prefix("Bearer ").unwrap_or(header);
        self.config
            .peers
            .iter()
            .find(|(_, t)| t == token)
            .map(|(id, _)| Participant::authenticated(id.clone()))
    }

    fn token_for(&self, peer: &ParticipantId) -> Option<&str> {
        self.config.peers.iter().find(|(id, _)| id == peer).map(|(_, t)| t.as_str())
    }

    // ---- catalog ----

    fn catalog_service(&self) -> catalog::Service<'_> {
        // Every authenticated peer sees every dataset; a real connector decides here.
        catalog::Service::new(&self.catalog, &|_: &Participant, _: &Dataset| true)
    }

    /// The catalog's offer a negotiation is about, as the provider holds it.
    pub fn catalog_offer(&self, n: &Negotiation) -> Option<MessageOffer> {
        self.catalog_service().offer(&Participant::authenticated(n.counterparty().clone()), &n.offer().id)
    }

    fn catalog_request(&self, from: &Participant, query: &str, body: &[u8]) -> Response {
        let request = match catalog::Message::decode(body, &Limits::default()) {
            Ok(catalog::Message::Request(r)) => r,
            Ok(_) => return Response::empty(400),
            Err(r) => return refused(&r),
        };
        let cursor = query.split('&').find_map(|kv| kv.strip_prefix("cursor="));
        let page = match cursor {
            Some(c) => Page::of(50).after(c),
            None => Page::of(50),
        };
        match self.catalog_service().catalog(from, &request, page) {
            Ok(page) => {
                let url = catalog::request_url(&self.config.base);
                let mut response = Response::from(&page.reply());
                response.link = page.link(&url);
                response
            }
            Err(r) => refused(&r),
        }
    }

    // ---- negotiation ----

    fn negotiation(&self, pid: &str) -> Option<Negotiation> {
        self.negotiations.get(pid).and_then(|s| Negotiation::from_snapshot(&s).ok())
    }

    fn negotiations(&self) -> impl Iterator<Item = Negotiation> {
        self.negotiations.all().into_iter().filter_map(|s| Negotiation::from_snapshot(&s).ok())
    }

    /// A negotiation message at `negotiations/request`, `negotiations/offers` (`pid` is
    /// `None`; `starter` receives it) or under one of our process ids.
    fn negotiation_message(
        self: &Arc<Self>,
        from: &Participant,
        pid: Option<&str>,
        starter: Role,
        body: &[u8],
    ) -> Response {
        let message = match negotiation::Message::decode(body, &Limits::default()) {
            Ok(m) => m,
            Err(r) => return refused(&r),
        };
        let current = match pid {
            Some(pid) => {
                let stored = self.negotiation(pid);
                // The body must name the process the path names.
                let role = stored.as_ref().map_or(starter, Negotiation::role);
                if !matches!(message.lookup(role), Some(Lookup::Local(p)) if p == pid) {
                    return refused(&negotiation::query(None, from).expect_err("unknown"));
                }
                stored
            }
            None => match message.lookup(starter) {
                Some(Lookup::Peer(peer)) => {
                    self.negotiations().find(|n| n.counterparty() == from.id() && n.peer_pid() == Some(peer))
                }
                _ => return refused(&negotiation::query(None, from).expect_err("unknown")),
            },
        };
        let step = self.with_ctx(|ctx| {
            negotiation::receive(current.as_ref(), negotiation::Inbound { from, message }, ctx)
        });
        match step.map(|s| self.commit_negotiation(s)) {
            Ok(Ok(done)) => {
                let response = done.reply().map_or_else(|| Response::empty(200), Response::from);
                for t in done.transitions() {
                    self.react_negotiation(done.negotiation(), Event::Received(*t));
                }
                response
            }
            Ok(Err(response)) => response,
            Err(r) => refused(&r),
        }
    }

    /// Stores what the step changed; only then may its reply and message leave.
    fn commit_negotiation(&self, step: negotiation::Step) -> Result<negotiation::Committed, Response> {
        if step.changed() {
            let n = step.next();
            let pid = n.local_pid().ok_or_else(|| Response::empty(500))?;
            if let Err(stored) = self.negotiations.put(pid, n.revision(), n.to_snapshot()) {
                eprintln!("  conflict on {pid}: stored revision {stored}, step writes {}", n.revision());
                return Err(Response::empty(503));
            }
        }
        let done = step.persisted();
        for t in done.transitions() {
            log(
                done.negotiation().role(),
                "negotiation",
                done.negotiation().local_pid(),
                t.from.map(negotiation::State::as_str),
                t.to.as_str(),
                &match t.cause {
                    negotiation::Cause::Sent(k) => format!("sent {k}"),
                    negotiation::Cause::Received(k) => format!("received {k}"),
                },
            );
        }
        Ok(done)
    }

    /// `POST /api/negotiations`: start a negotiation for an offer from a provider's catalog.
    fn start_negotiation(self: &Arc<Self>, body: &[u8]) -> Response {
        let Some(([provider, address, offer, dataset], _)) =
            fields(body, ["providerId", "connectorAddress", "offerId", "datasetId"])
        else {
            return Response::json(
                400,
                r#"{"error":"providerId, connectorAddress, offerId and datasetId are required"}"#,
            );
        };
        let request = (|| {
            Some(negotiation::Request {
                offer: MessageOffer::new(offer.parse().ok()?, dataset.parse().ok()?).permit(Rule::new("use")),
                provider: provider.parse().ok()?,
                provider_address: address.parse().ok()?,
                callback: self.config.base.clone(),
            })
        })();
        let Some(request) = request else {
            return Response::json(400, r#"{"error":"an id or address is not valid"}"#);
        };
        let step = match self.with_ctx(|ctx| negotiation::request(request, ctx)) {
            Ok(step) => step,
            Err(r) => return refused(&r),
        };
        match self.commit_negotiation(step) {
            Ok(done) => {
                let pid = done.negotiation().local_pid().unwrap_or_default().to_owned();
                self.send_negotiation_later(&pid, done.outbound().cloned());
                Response::json(201, json!({ "consumerPid": pid }).to_string())
            }
            Err(response) => response,
        }
    }

    fn react_negotiation(self: &Arc<Self>, n: &Negotiation, event: Event<negotiation::Transition>) {
        let acts = self.policy.negotiation(self, n, event);
        let Some(pid) = n.local_pid().map(str::to_owned) else { return };
        if acts.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            for act in acts {
                std::thread::sleep(PAUSE);
                if let Err(e) = this.act_on_negotiation(&pid, act) {
                    eprintln!("  {act:?} on {pid}: {e}");
                    return;
                }
            }
        });
    }

    /// Takes one decision on a stored negotiation, stores it and sends what it says.
    pub fn act_on_negotiation(self: &Arc<Self>, pid: &str, act: Act) -> Result<(), String> {
        use negotiation::Pending;
        let n = self.negotiation(pid).ok_or("no such negotiation")?;
        let offer = self.catalog_offer(&n);
        let state = n.state();
        let step = self.with_ctx(|ctx| {
            Some(match (act, n.pending(), offer) {
                (Act::Offer, Some(Pending::Request(d)), Some(offer)) => d.counter(offer, ctx),
                (Act::Agree, Some(Pending::Request(d)), Some(offer)) => match d.agree(&offer, ctx) {
                    // A provider agrees only to what it offers.
                    Err(r) if r.code() == dataspace::Code::OfferMismatch => {
                        n.terminate(Reason::new("We offer other terms.").with_code("offer-mismatch"), ctx)
                    }
                    step => step,
                },
                (Act::Agree, Some(Pending::Accepted(d)), _) => d.agree(ctx),
                (Act::Finalize, Some(Pending::Verified(d)), _) => d.finalize(ctx),
                (Act::Accept, Some(Pending::Offer(d)), _) => d.accept(ctx),
                (Act::Counter, Some(Pending::Offer(d)), _) => {
                    let same = d.offer().clone();
                    d.counter(same, ctx)
                }
                (Act::Verify, Some(Pending::Agreement(d)), _) => d.verify(ctx),
                (Act::Terminate, _, _) => n.terminate(Reason::new("The negotiation ends here."), ctx),
                _ => return None,
            })
        });
        let step = step.ok_or_else(|| format!("{act:?} is not possible in {state}"))?;
        let done = self.commit_negotiation(step.map_err(|r| r.to_string())?).map_err(|_| "store conflict")?;
        if let Some(out) = done.outbound() {
            self.send_negotiation(pid, out);
        }
        Ok(())
    }

    fn send_negotiation_later(self: &Arc<Self>, pid: &str, out: Option<negotiation::Outbound>) {
        let Some(out) = out else { return };
        let (this, pid) = (Arc::clone(self), pid.to_owned());
        std::thread::spawn(move || {
            std::thread::sleep(PAUSE);
            this.send_negotiation(&pid, &out);
        });
    }

    /// POSTs a message until the peer acknowledges it, then reads the acknowledgement.
    fn send_negotiation(self: &Arc<Self>, pid: &str, out: &negotiation::Outbound) {
        let Some(ack) = self.post(out.url(), out.body(), out.audience()) else { return };
        let Ok(message @ negotiation::Message::Ack(_)) =
            negotiation::Message::decode(ack.as_bytes(), &Limits::default())
        else {
            return;
        };
        let from = Participant::authenticated(out.audience().clone());
        let Some(current) = self.negotiation(pid) else { return };
        let step = self.with_ctx(|ctx| {
            negotiation::receive(Some(&current), negotiation::Inbound { from: &from, message }, ctx)
        });
        if let Ok(step) = step {
            let learned = step.changed();
            if let Ok(done) = self.commit_negotiation(step)
                && learned
            {
                self.react_negotiation(done.negotiation(), Event::Acknowledged);
            }
        }
    }

    // ---- transfer ----

    fn transfer(&self, pid: &str) -> Option<Transfer> {
        self.transfers.get(pid).and_then(|s| Transfer::from_snapshot(&s).ok())
    }

    fn transfer_message(self: &Arc<Self>, from: &Participant, pid: Option<&str>, body: &[u8]) -> Response {
        let message = match transfer::Message::decode(body, &Limits::default()) {
            Ok(m) => m,
            Err(r) => return refused(&r),
        };
        let current = match pid {
            Some(pid) => {
                let stored = self.transfer(pid);
                let role = stored.as_ref().map_or(Role::Provider, Transfer::role);
                if !matches!(message.lookup(role), Some(Lookup::Local(p)) if p == pid) {
                    return refused(&transfer::query(None, from).expect_err("unknown"));
                }
                stored
            }
            None => match message.lookup(Role::Provider) {
                Some(Lookup::Peer(peer)) => self
                    .transfers
                    .all()
                    .into_iter()
                    .filter_map(|s| Transfer::from_snapshot(&s).ok())
                    .find(|t| t.counterparty() == from.id() && t.peer_pid() == Some(peer)),
                _ => return refused(&transfer::query(None, from).expect_err("unknown")),
            },
        };
        // A request names its agreement: the provider's negotiation that holds it.
        let agreement = message
            .agreement_id()
            .and_then(|id| self.negotiations().find(|n| n.agreement().is_some_and(|a| &a.id == id)));
        let step = self.with_ctx(|ctx| {
            let inbound = transfer::Inbound { from, message, negotiation: agreement.as_ref() };
            transfer::receive(current.as_ref(), inbound, ctx)
        });
        match step.map(|s| self.commit_transfer(s)) {
            Ok(Ok(done)) => {
                let response = done.reply().map_or_else(|| Response::empty(200), Response::from);
                let pid = done.transfer().local_pid().unwrap_or_default().to_owned();
                // A repeated request after the start: the start again.
                self.send_transfer_later(&pid, done.outbound().cloned());
                for t in done.transitions() {
                    self.react_transfer(done.transfer(), Event::Received(*t));
                }
                response
            }
            Ok(Err(response)) => response,
            Err(r) => refused(&r),
        }
    }

    fn commit_transfer(&self, step: transfer::Step) -> Result<transfer::Committed, Response> {
        if step.changed() {
            let t = step.next();
            let pid = t.local_pid().ok_or_else(|| Response::empty(500))?;
            if let Err(stored) = self.transfers.put(pid, t.revision(), t.to_snapshot()) {
                eprintln!("  conflict on {pid}: stored revision {stored}, step writes {}", t.revision());
                return Err(Response::empty(503));
            }
        }
        let done = step.persisted();
        for t in done.transitions() {
            log(
                done.transfer().role(),
                "transfer",
                done.transfer().local_pid(),
                t.from.map(transfer::State::as_str),
                t.to.as_str(),
                &match t.cause {
                    transfer::Cause::Sent(k) => format!("sent {k}"),
                    transfer::Cause::Received(k) => format!("received {k}"),
                },
            );
        }
        Ok(done)
    }

    /// `POST /api/transfers`: start a transfer under an agreement this connector holds as
    /// consumer.
    fn start_transfer(self: &Arc<Self>, body: &[u8]) -> Response {
        let Some(([provider, address, agreement, format], _)) =
            fields(body, ["providerId", "connectorAddress", "agreementId", "format"])
        else {
            return Response::json(
                400,
                r#"{"error":"providerId, connectorAddress, agreementId and format are required"}"#,
            );
        };
        let found = self.negotiations().find(|n| {
            n.role() == Role::Consumer && n.agreement().is_some_and(|a| a.id.as_str() == agreement)
        });
        let imported = || {
            let n = self.policy.unknown_agreement(&self.config.id, &provider, &address, &agreement)?;
            self.import(&n);
            Some(n)
        };
        let Some(n) = found.or_else(imported) else {
            return Response::json(404, r#"{"error":"no agreement with that id"}"#);
        };
        let step = self.with_ctx(|ctx| {
            transfer::request(
                transfer::Request {
                    negotiation: &n,
                    format,
                    data_address: None,
                    callback: self.config.base.clone(),
                },
                ctx,
            )
        });
        let step = match step {
            Ok(step) => step,
            Err(r) => return refused(&r),
        };
        match self.commit_transfer(step) {
            Ok(done) => {
                let pid = done.transfer().local_pid().unwrap_or_default().to_owned();
                self.send_transfer_later(&pid, done.outbound().cloned());
                Response::json(201, json!({ "consumerPid": pid }).to_string())
            }
            Err(response) => response,
        }
    }

    fn react_transfer(self: &Arc<Self>, t: &Transfer, event: Event<transfer::Transition>) {
        let acts = self.policy.transfer(self, t, event);
        let Some(pid) = t.local_pid().map(str::to_owned) else { return };
        if acts.is_empty() {
            return;
        }
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            for act in acts {
                std::thread::sleep(PAUSE);
                if let Err(e) = this.act_on_transfer(&pid, act) {
                    eprintln!("  {act:?} on {pid}: {e}");
                    return;
                }
            }
        });
    }

    /// Where a pull consumer reads the data, with a fresh token.
    fn data_address(&self, t: &Transfer) -> DataAddress {
        let mut token = [0u8; 16];
        getrandom::fill(&mut token).expect("the operating system's random source");
        let token: String = token.iter().fold(String::new(), |mut s, b| {
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{b:02x}"));
            s
        });
        DataAddress::new("https://w3id.org/idsa/v4.1/HTTP")
            .with_endpoint(self.config.base.join(&["data", t.target().as_str()]))
            .with_property("authorization", Secret::new(token))
    }

    /// Takes one action on a stored transfer, stores it and sends what it says.
    pub fn act_on_transfer(self: &Arc<Self>, pid: &str, act: Act) -> Result<(), String> {
        let t = self.transfer(pid).ok_or("no such transfer")?;
        let pull_provider = t.role() == Role::Provider && !t.is_push();
        let address = pull_provider.then(|| self.data_address(&t));
        let state = t.state();
        let step = self.with_ctx(|ctx| {
            Some(match (act, t.pending()) {
                (Act::Start, Some(transfer::Pending::Request(d))) => d.start(address, ctx),
                (Act::Suspend, _) => t.suspend(Reason::new("Paused."), ctx),
                (Act::Resume, _) => t.resume(address, ctx),
                (Act::Complete, _) => t.complete(ctx),
                (Act::Terminate, _) => t.terminate(Reason::new("The transfer ends here."), ctx),
                _ => return None,
            })
        });
        let step = step.ok_or_else(|| format!("{act:?} is not possible in {state}"))?;
        let done = self.commit_transfer(step.map_err(|r| r.to_string())?).map_err(|_| "store conflict")?;
        if let Some(out) = done.outbound() {
            self.send_transfer(pid, out);
        }
        Ok(())
    }

    fn send_transfer_later(self: &Arc<Self>, pid: &str, out: Option<transfer::Outbound>) {
        let Some(out) = out else { return };
        let (this, pid) = (Arc::clone(self), pid.to_owned());
        std::thread::spawn(move || {
            std::thread::sleep(PAUSE);
            this.send_transfer(&pid, &out);
        });
    }

    fn send_transfer(self: &Arc<Self>, pid: &str, out: &transfer::Outbound) {
        let Some(ack) = self.post(out.url(), out.body(), out.audience()) else { return };
        let Ok(message @ transfer::Message::Ack(_)) =
            transfer::Message::decode(ack.as_bytes(), &Limits::default())
        else {
            return;
        };
        let from = Participant::authenticated(out.audience().clone());
        let Some(current) = self.transfer(pid) else { return };
        let step = self.with_ctx(|ctx| {
            transfer::receive(
                Some(&current),
                transfer::Inbound { from: &from, message, negotiation: None },
                ctx,
            )
        });
        if let Ok(step) = step {
            let learned = step.changed();
            if let Ok(done) = self.commit_transfer(step)
                && learned
            {
                self.react_transfer(done.transfer(), Event::Acknowledged);
            }
        }
    }

    // ---- sending ----

    /// POSTs `body` to `url` until the peer answers 2xx (its body) or refuses for good
    /// (`None`). A 404, 409, 429 or 5xx is retried: the peer may not be ready for the message
    /// yet, and the receiver answers a copy as it answered the original.
    fn post(&self, url: &str, body: &str, audience: &ParticipantId) -> Option<String> {
        let auth = self.token_for(audience).map(|t| format!("Bearer {t}"));
        for attempt in 1..=ATTEMPTS {
            let mut request = self.http.post(url).content_type("application/json");
            if let Some(auth) = &auth {
                request = request.header("Authorization", auth);
            }
            match request.send(body) {
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    let text = response.body_mut().read_to_string().unwrap_or_default();
                    if (200..300).contains(&status) {
                        eprintln!("  sent {url}: {status}");
                        return Some(text);
                    }
                    if !matches!(status, 404 | 409 | 429 | 500..=599) {
                        eprintln!("  sent {url}: refused {status} {text}");
                        return None;
                    }
                    eprintln!("  sent {url}: {status}, attempt {attempt}");
                }
                Err(e) => eprintln!("  sent {url}: {e}, attempt {attempt}"),
            }
            std::thread::sleep(PAUSE);
        }
        None
    }

    fn list(store: &Store) -> Response {
        let items: Vec<Value> = store
            .all()
            .iter()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .map(|v| {
                json!({ "pid": v.get(if v["role"] == "provider" { "providerPid" } else { "consumerPid" }),
                        "role": v["role"], "state": v["state"], "counterparty": v["counterparty"],
                        "agreement": v.pointer("/agreement/@id").or_else(|| v.get("agreementId")) })
            })
            .collect();
        Response::json(200, Value::Array(items).to_string())
    }
}

fn log(role: Role, what: &str, pid: Option<&str>, from: Option<&str>, to: &str, cause: &str) {
    eprintln!("{role} {what} {}: {} → {to}, {cause}", pid.unwrap_or("?"), from.unwrap_or("·"));
}

/// The named string fields of a plain JSON body.
fn fields<const N: usize>(body: &[u8], names: [&str; N]) -> Option<([String; N], Value)> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let mut out: [String; N] = std::array::from_fn(|_| String::new());
    for (slot, name) in out.iter_mut().zip(names) {
        value.get(name)?.as_str()?.clone_into(slot);
    }
    Some((out, value))
}

/// Percent-decodes one path segment.
fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dataspace::catalog::{AccessService, DataService, Distribution};
    use dataspace::policy::CatalogOffer;

    const CONTEXT: &str = r#"["https://w3id.org/dspace/2025/1/context.jsonld"]"#;

    fn connector() -> Arc<Connector> {
        let base: CallbackUrl = "https://provider.example/dsp".parse().unwrap();
        let service = DataService::new("urn:service:dsp".parse().unwrap(), base.clone());
        let dataset = Dataset::new(
            "urn:dataset:1".parse().unwrap(),
            CatalogOffer::new("urn:offer:1".parse().unwrap()).permit(Rule::new("use")),
            Distribution::new("HttpData-PULL", AccessService::Service(service.id.clone())),
        );
        let id: ParticipantId = "did:web:provider.example".parse().unwrap();
        let catalog =
            Catalog::new("urn:catalog:1".parse().unwrap(), id.clone(), service).with_dataset(dataset);
        let peers = vec![("did:web:consumer.example".parse().unwrap(), "s3cret".to_owned())];
        Connector::new(Config { id, base, peers, allow_http: false }, catalog, Box::new(Trade))
    }

    fn request(callback: &str) -> String {
        format!(
            r#"{{"@context":{CONTEXT},"@type":"ContractRequestMessage","consumerPid":"urn:c:1",
            "offer":{{"@type":"Offer","@id":"urn:offer:1","target":"urn:dataset:1","permission":[{{"action":"use"}}]}},
            "callbackAddress":"{callback}"}}"#
        )
    }

    #[test]
    fn a_request_without_a_known_token_is_401_before_the_crate_reads_it() {
        let c = connector();
        let body = request("https://consumer.example/dsp");
        for auth in [None, Some("Bearer wrong"), Some("")] {
            let r = c.protocol("POST", "/negotiations/request", "", auth, body.as_bytes());
            assert_eq!(r.status, 401);
            assert_eq!(r.body, "");
        }
        let r = c.protocol("POST", "/negotiations/request", "", Some("Bearer s3cret"), body.as_bytes());
        assert_eq!(r.status, 201, "{}", r.body);
    }

    #[test]
    fn a_body_that_names_another_process_than_the_path_is_unknown() {
        let c = connector();
        let r = c.protocol(
            "POST",
            "/negotiations/request",
            "",
            Some("Bearer s3cret"),
            request("https://consumer.example/dsp").as_bytes(),
        );
        let ppid =
            serde_json::from_str::<Value>(&r.body).unwrap()["providerPid"].as_str().unwrap().to_owned();
        let termination = |pid: &str| {
            format!(
                r#"{{"@context":{CONTEXT},"@type":"ContractNegotiationTerminationMessage","providerPid":"{pid}","consumerPid":"urn:c:1"}}"#
            )
        };
        // The path names our process, the body another one.
        let r = c.protocol(
            "POST",
            &format!("/negotiations/{ppid}/termination"),
            "",
            Some("Bearer s3cret"),
            termination("urn:other").as_bytes(),
        );
        assert_eq!(r.status, 404, "{}", r.body);
        // A starting endpoint with a body that names a process.
        let r = c.protocol(
            "POST",
            "/negotiations/request",
            "",
            Some("Bearer s3cret"),
            termination(&ppid).as_bytes(),
        );
        assert_eq!(r.status, 404, "{}", r.body);
        // Path and body agree.
        let r = c.protocol(
            "POST",
            &format!("/negotiations/{ppid}/termination"),
            "",
            Some("Bearer s3cret"),
            termination(&ppid).as_bytes(),
        );
        assert_eq!(r.status, 200, "{}", r.body);
    }

    #[test]
    fn a_plain_http_callback_is_refused_unless_configured() {
        let c = connector();
        let r = c.protocol(
            "POST",
            "/negotiations/request",
            "",
            Some("Bearer s3cret"),
            request("http://consumer.example/dsp").as_bytes(),
        );
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("callback.refused"), "{}", r.body);
    }

    #[test]
    fn a_transfer_under_an_agreement_never_negotiated_is_refused() {
        let c = connector();
        let body = r#"{"providerId":"did:web:provider.example","connectorAddress":"https://provider.example/dsp",
                       "agreementId":"ATPC0101","format":"HttpData-PULL"}"#;
        let r = c.api("POST", "/transfers", body.as_bytes());
        assert_eq!(r.status, 404, "{}", r.body);
        assert_eq!(c.api("GET", "/negotiations", b"").body, "[]", "nothing imported");
    }

    #[test]
    fn the_tck_policy_imports_only_the_tcks_agreements() {
        let local: ParticipantId = "CONNECTOR_UNDER_TEST".parse().unwrap();
        let tck = crate::tck::Tck;
        assert!(
            tck.unknown_agreement(&local, "TCK_PARTICIPANT", "http://localhost:8083", "ATPC0101").is_some()
        );
        assert!(
            tck.unknown_agreement(&local, "TCK_PARTICIPANT", "http://localhost:8083", "urn:agreement:1")
                .is_none()
        );
    }

    #[test]
    fn the_version_document_names_the_base_path() {
        let r = connector().version_document();
        assert_eq!(r.body, r#"{"protocolVersions":[{"binding":"HTTPS","path":"/dsp","version":"2025-1"}]}"#);
    }
}
