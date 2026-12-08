//! A Dataspace Protocol connector in about 1,400 lines: the `dataspace` crate's steps, an HTTP
//! server, an HTTP client, a clock, random bytes and a store in memory.
//!
//! ```text
//! DSP_ID=did:web:localhost%3A8080 DSP_PEERS='did:web:peer.example=secret' cargo run
//! ```
//!
//! | Variable | Default | |
//! |---|---|---|
//! | `DSP_LISTEN` | `127.0.0.1:8080` | where to listen |
//! | `DSP_BASE` | `http://localhost:8080/dsp` | the public protocol address |
//! | `DSP_ID` | `did:web:localhost%3A8080` | this connector's participant id |
//! | `DSP_PEERS` | – | `participant=token;…`: the bearer token each peer shares |
//! | `DSP_ALLOW_HTTP` | – | `1`: admit callback addresses on plain HTTP |
//! | `DSP_TCK` | – | `1`: play the connector under test of the DSP TCK |

mod connector;
mod tck;

use std::io::Read;
use std::process::ExitCode;
use std::sync::Arc;

use dataspace::catalog::{AccessService, Catalog, DataService, Dataset, Distribution};
use dataspace::id::ParticipantId;
use dataspace::policy::{CatalogOffer, Rule};
use dataspace::{CallbackUrl, Limits};

use connector::{Config, Connector, Policy, Trade};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let var = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_owned());
    let listen = var("DSP_LISTEN", "127.0.0.1:8080");
    let base: CallbackUrl = var("DSP_BASE", "http://localhost:8080/dsp").parse()?;
    let id: ParticipantId = var("DSP_ID", "did:web:localhost%3A8080").parse()?;
    let tck = var("DSP_TCK", "") == "1";
    let mut peers = Vec::new();
    for entry in var("DSP_PEERS", "").split(';').filter(|e| !e.is_empty()) {
        let (peer, token) = entry.split_once('=').ok_or("DSP_PEERS: expected participant=token")?;
        peers.push((peer.parse()?, token.to_owned()));
    }

    let catalog = catalog(&base, &id, tck)?;
    let policy: Box<dyn Policy> = if tck { Box::new(tck::Tck) } else { Box::new(Trade) };
    let config =
        Config { id, base: base.clone(), peers, allow_http: tck || var("DSP_ALLOW_HTTP", "") == "1" };
    let connector = Connector::new(config, catalog, policy);
    if tck {
        for agreement in tck::provider_agreements(connector.id()) {
            connector.import(&agreement);
        }
    }

    let server = tiny_http::Server::http(&listen).map_err(|e| format!("{listen}: {e}"))?;
    eprintln!("{} listening on {listen}; protocol at {base}", connector.id().as_str());
    for worker in spawn(server, &connector, &base) {
        let _ = worker.join();
    }
    Ok(())
}

/// The catalog: one dataset of our own, and the TCK's.
fn catalog(base: &CallbackUrl, id: &ParticipantId, tck: bool) -> Result<Catalog, Box<dyn std::error::Error>> {
    let service = DataService::new("urn:service:dsp".parse()?, base.clone());
    let weather = Dataset::new(
        "urn:dataset:weather".parse()?,
        CatalogOffer::new("urn:offer:weather".parse()?).permit(Rule::new("use")),
        Distribution::new("HttpData-PULL", AccessService::Service(service.id.clone())),
    )
    .titled("Weather observations")?;
    let mut catalog =
        Catalog::new("urn:catalog:main".parse()?, id.clone(), service.clone()).with_dataset(weather);
    if tck {
        for dataset in tck::datasets(&service) {
            catalog = catalog.with_dataset(dataset);
        }
    }
    Ok(catalog)
}

/// Eight threads that answer what `server` receives: the protocol under `base`'s path, the
/// management API under `/api`, the version document on the host.
fn spawn(
    server: tiny_http::Server,
    connector: &Arc<Connector>,
    base: &CallbackUrl,
) -> Vec<std::thread::JoinHandle<()>> {
    let server = Arc::new(server);
    let prefix = base.as_str().splitn(4, '/').nth(3).map_or_else(String::new, |p| format!("/{p}"));
    (0..8)
        .map(|_| {
            let (server, connector, prefix) = (Arc::clone(&server), Arc::clone(connector), prefix.clone());
            std::thread::spawn(move || {
                while let Ok(request) = server.recv() {
                    serve(&connector, &prefix, request);
                }
            })
        })
        .collect()
}

fn serve(connector: &Arc<Connector>, prefix: &str, mut request: tiny_http::Request) {
    let method = request.method().as_str().to_owned();
    let url = request.url().to_owned();
    let (path, query) = url.split_once('?').unwrap_or((url.as_str(), ""));
    let auth = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .map(|h| h.value.as_str().to_owned());
    // One byte more than the crate accepts, so that it refuses the body as too large.
    let limit = Limits::default().max_message_bytes as u64 + 1;
    let mut body = Vec::new();
    let _ = request.as_reader().take(limit).read_to_end(&mut body);

    let response = if method == "GET" && path == dataspace::version::PATH {
        connector.version_document()
    } else if let Some(rest) = path.strip_prefix("/api").filter(|r| r.starts_with('/')) {
        connector.api(&method, rest, &body)
    } else if let Some(rest) = path.strip_prefix(prefix).filter(|r| r.is_empty() || r.starts_with('/')) {
        connector.protocol(&method, rest, query, auth.as_deref(), &body)
    } else {
        connector::Response { status: 404, body: String::new(), link: None }
    };
    eprintln!("{method} {path} → {}", response.status);

    let mut reply = tiny_http::Response::from_string(response.body.clone()).with_status_code(response.status);
    if !response.body.is_empty()
        && let Ok(h) = tiny_http::Header::from_bytes("Content-Type", "application/json")
    {
        reply = reply.with_header(h);
    }
    if let Some(link) = response.link.as_deref().and_then(|l| tiny_http::Header::from_bytes("Link", l).ok()) {
        reply = reply.with_header(link);
    }
    let _ = request.respond(reply);
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::Value;

    use super::{Arc, CallbackUrl, Config, Connector, ParticipantId, Trade, catalog, spawn};

    /// A connector on an ephemeral port that shares `token` with `peer`.
    fn start(id: &str, peer: &str, token: &str) -> (Arc<Connector>, String) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let base: CallbackUrl = format!("http://127.0.0.1:{port}/dsp").parse().unwrap();
        let id: ParticipantId = id.parse().unwrap();
        let config = Config {
            id: id.clone(),
            base: base.clone(),
            peers: vec![(peer.parse().unwrap(), token.to_owned())],
            allow_http: true,
        };
        let connector = Connector::new(config, catalog(&base, &id, false).unwrap(), Box::new(Trade));
        drop(spawn(server, &connector, &base));
        (connector, base.as_str().to_owned())
    }

    /// The first of `kind` the connector lists, once it is in `state`.
    fn wait_for(c: &Arc<Connector>, kind: &str, state: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let list: Value = serde_json::from_str(&c.api("GET", kind, b"").body).unwrap();
            if let Some(p) = list.as_array().and_then(|l| l.first()).filter(|p| p["state"] == state) {
                return p.clone();
            }
            assert!(Instant::now() < deadline, "no {kind} in {state}: {list}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Two connectors negotiate the provider's offer and start a transfer under the
    /// agreement, with three management calls.
    #[test]
    fn two_connectors_negotiate_and_transfer() {
        let (provider, provider_base) = start("did:web:provider", "did:web:consumer", "s3cret");
        let (consumer, _) = start("did:web:consumer", "did:web:provider", "s3cret");

        let negotiate = format!(
            r#"{{"providerId":"did:web:provider","connectorAddress":"{provider_base}",
                "offerId":"urn:offer:weather","datasetId":"urn:dataset:weather"}}"#
        );
        let r = consumer.api("POST", "/negotiations", negotiate.as_bytes());
        assert_eq!(r.status, 201, "{}", r.body);
        let agreement = wait_for(&consumer, "/negotiations", "FINALIZED")["agreement"].clone();
        wait_for(&provider, "/negotiations", "FINALIZED");

        let transfer = format!(
            r#"{{"providerId":"did:web:provider","connectorAddress":"{provider_base}",
                "agreementId":{agreement},"format":"HttpData-PULL"}}"#
        );
        let r = consumer.api("POST", "/transfers", transfer.as_bytes());
        assert_eq!(r.status, 201, "{}", r.body);
        wait_for(&consumer, "/transfers", "STARTED");
        wait_for(&provider, "/transfers", "STARTED");
    }
}
