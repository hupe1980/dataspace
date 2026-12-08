//! The bodies the Dataspace Protocol TCK sends, as it builds them: every one decodes, and the
//! state machines answer them as the TCK's tests expect.

use dataspace::negotiation::{self, Inbound, Message, Negotiation, Pending, State};
use dataspace::transfer;
use dataspace::{CallbackUrl, Ctx, Limits, Participant, Timestamp};

const TCK: &str = "TCK_PARTICIPANT";
const CUT: &str = "did:web:cut.example";
const CONTEXT: &str = r#"["https://w3id.org/dspace/2025/1/context.jsonld"]"#;

/// The TCK calls back on plain HTTP on localhost.
fn any_callback(_: &CallbackUrl) -> bool {
    true
}

struct Side {
    stored: Option<Negotiation>,
    n: u8,
}

impl Side {
    fn new() -> Self {
        Self { stored: None, n: 0 }
    }

    fn receive(&mut self, body: &str) -> Result<u16, dataspace::Refusal> {
        let message = Message::decode(body.as_bytes(), &Limits::default())?;
        self.n += 1;
        let local = CUT.parse().unwrap();
        let ctx = Ctx {
            now: Timestamp::from_unix_millis(0),
            entropy: [self.n; 32],
            local: &local,
            callbacks: &any_callback,
        };
        let from = Participant::authenticated(TCK.parse().unwrap());
        let step = negotiation::receive(self.stored.as_ref(), Inbound { from: &from, message }, &ctx)?;
        self.stored = Some(step.next().clone());
        Ok(step.persisted().reply().map_or(0, dataspace::Reply::status))
    }

    fn act(&mut self, f: impl FnOnce(&Negotiation, &Ctx<'_>) -> negotiation::Step) {
        self.n += 1;
        let local = CUT.parse().unwrap();
        let ctx = Ctx {
            now: Timestamp::from_unix_millis(0),
            entropy: [self.n; 32],
            local: &local,
            callbacks: &any_callback,
        };
        let step = f(self.stored.as_ref().unwrap(), &ctx);
        self.stored = Some(step.next().clone());
    }

    fn ppid(&self) -> String {
        self.stored.as_ref().unwrap().provider_pid().unwrap().as_str().into()
    }
}

/// `NegotiationFunctions.createContractRequest`: an `@id`, an offer with `@type`, a
/// permission with the plural `constraints`, a callback on plain HTTP.
fn initial_request() -> String {
    format!(
        r#"{{"@id":"5a7d6c1e-0c55-4a7e-9a0e-2a1d0f3b8c11","@type":"ContractRequestMessage","@context":{CONTEXT},
        "consumerPid":"urn:uuid:tck-consumer-1",
        "offer":{{"@id":"CD123:ACN0304:456","target":"ACN0304","@type":"Offer",
                 "permission":[{{"action":"use","constraints":[]}}]}},
        "callbackAddress":"http://localhost:8083"}}"#
    )
}

/// `NegotiationFunctions.createCounterOffer`: a fresh `@id` every time.
fn counter_offer(id: &str, ppid: &str) -> String {
    format!(
        r#"{{"@id":"{id}","@type":"ContractRequestMessage","@context":{CONTEXT},
        "providerPid":"{ppid}","consumerPid":"urn:uuid:tck-consumer-1",
        "offer":{{"@type":"Offer","@id":"CD123:ACN0304:456","permission":[{{"action":"use","constraints":[]}}],
                 "target":"ACN0304","assignee":"{TCK}"}}}}"#
    )
}

fn catalogue_offer() -> dataspace::policy::MessageOffer {
    dataspace::policy::MessageOffer::new("CD123:ACN0304:456".parse().unwrap(), "ACN0304".parse().unwrap())
        .permit(dataspace::policy::Rule::new("use"))
}

#[test]
fn the_initial_request_starts_a_negotiation() {
    let mut provider = Side::new();
    assert_eq!(provider.receive(&initial_request()), Ok(201));
    let n = provider.stored.as_ref().unwrap();
    assert_eq!(n.state(), State::Requested);
    assert_eq!(n.peer_address().as_str(), "http://localhost:8083");
    assert!(n.offer().terms() == catalogue_offer().terms(), "`constraints: []` adds nothing");
}

/// CN:03-04: two counter-offers with the same terms are two messages; the second is refused
/// while the negotiation is REQUESTED.
#[test]
fn a_second_counter_offer_with_another_id_is_refused() {
    let mut provider = Side::new();
    provider.receive(&initial_request()).unwrap();
    provider.act(|n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(catalogue_offer(), ctx).unwrap(),
        _ => unreachable!(),
    });
    let ppid = provider.ppid();
    assert_eq!(provider.receive(&counter_offer("8d1f0b2a-1", &ppid)), Ok(200));
    let refusal = provider.receive(&counter_offer("8d1f0b2a-2", &ppid)).unwrap_err();
    let status = refusal.peer_reply().status();
    assert!((400..500).contains(&status) && status != 404, "{refusal}");
    assert_eq!(provider.stored.as_ref().unwrap().state(), State::Requested);
}

/// The same body again, `@id` and all, is a retransmission: answered as before.
#[test]
fn the_same_counter_offer_again_is_a_copy() {
    let mut provider = Side::new();
    provider.receive(&initial_request()).unwrap();
    provider.act(|n, ctx| match n.pending() {
        Some(Pending::Request(d)) => d.counter(catalogue_offer(), ctx).unwrap(),
        _ => unreachable!(),
    });
    let ppid = provider.ppid();
    let body = counter_offer("8d1f0b2a-1", &ppid);
    assert_eq!(provider.receive(&body), Ok(200));
    let revision = provider.stored.as_ref().unwrap().revision();
    assert_eq!(provider.receive(&body), Ok(200));
    assert_eq!(provider.stored.as_ref().unwrap().revision(), revision);
}

/// `createAgreement`: a nanosecond timestamp and a top-level `callbackAddress` the
/// 2025-1 schema does not define.
#[test]
fn the_agreement_message_decodes() {
    let body = format!(
        r#"{{"@id":"a1","@type":"ContractAgreementMessage","@context":{CONTEXT},
        "providerPid":"urn:uuid:p","consumerPid":"urn:uuid:c",
        "agreement":{{"@type":"Agreement","@id":"4b7e1a2c","target":"ACNC0101",
                     "permission":[{{"action":"use","constraints":[]}}],
                     "timestamp":"2026-12-08T10:15:30.123456789Z","assignee":"{CUT}","assigner":"{TCK}"}},
        "callbackAddress":"http://localhost:8083"}}"#
    );
    let message = Message::decode(body.as_bytes(), &Limits::default()).unwrap();
    assert!(matches!(message, Message::Agreement(_)));
}

/// `createTermination`: the code "1" and reasons as objects.
#[test]
fn the_termination_message_decodes() {
    let body = format!(
        r#"{{"@id":"t1","@type":"ContractNegotiationTerminationMessage","@context":{CONTEXT},
        "providerPid":"urn:uuid:p","consumerPid":"urn:uuid:c","code":"1","reason":[{{"message":"done"}}]}}"#
    );
    let Message::Termination(t) = Message::decode(body.as_bytes(), &Limits::default()).unwrap() else {
        panic!("a termination");
    };
    assert_eq!(t.code.as_deref(), Some("1"));
    assert_eq!(t.reason, [r#"{"message":"done"}"#]);
}

/// `TransferFunctions.dataAddress()`: no endpoint properties.
#[test]
fn the_transfer_start_decodes() {
    let body = format!(
        r#"{{"@id":"s1","@type":"TransferStartMessage","@context":{CONTEXT},
        "providerPid":"urn:uuid:p","consumerPid":"urn:uuid:c",
        "dataAddress":{{"@type":"DataAddress","endpoint":"http://example.com",
                       "endpointType":"https://w3id.org/idsa/v4.1/HTTP"}}}}"#
    );
    let transfer::Message::Start(s) = transfer::Message::decode(body.as_bytes(), &Limits::default()).unwrap()
    else {
        panic!("a start");
    };
    assert_eq!(s.data_address.unwrap().endpoint(), Some("http://example.com"));
}

/// `createTransferRequest`: a pull request without a data address, in the TCK's format.
#[test]
fn the_transfer_request_decodes() {
    let body = format!(
        r#"{{"@id":"r1","@type":"TransferRequestMessage","@context":{CONTEXT},
        "consumerPid":"urn:uuid:c","agreementId":"ATP0101","format":"HttpData-PULL",
        "callbackAddress":"http://localhost:8083"}}"#
    );
    let transfer::Message::Request(r) =
        transfer::Message::decode(body.as_bytes(), &Limits::default()).unwrap()
    else {
        panic!("a request");
    };
    assert_eq!(r.agreement_id.as_str(), "ATP0101");
    assert!(r.data_address.is_none());
}
