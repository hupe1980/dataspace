//! Every role × state × message against the table: accepted exactly where it has a row.
#![cfg(feature = "testing")]

mod common;

use common::{CONSUMER, CPID, PPID, PROVIDER, stored};
use dataspace::negotiation::Message;
use dataspace::negotiation::{
    AgreementVerification, ContractAgreement, ContractOffer, ContractRequest, EventType, NegotiationEvent,
    NegotiationTermination,
};
use dataspace::negotiation::{
    Cause, Ctx, Inbound, MessageKind, Pending, Reason, Role, State, TABLE, lookup, receive,
};
use dataspace::policy::{Agreement, MessageOffer, Rule};
use dataspace::{Participant, Timestamp};

fn message(kind: MessageKind) -> Message {
    let (p, c) = (PPID.parse().unwrap(), CPID.parse().unwrap());
    let offer = MessageOffer::new(
        "urn:offer:1".parse().unwrap(),
        "urn:uuid:3dd1add8-4d2d-569e-d634-8394a8836a88".parse().unwrap(),
    )
    .permit(Rule::new("use"));
    match kind {
        MessageKind::Request => Message::Request(ContractRequest {
            id: None,
            provider_pid: Some(p),
            consumer_pid: c,
            offer,
            callback_address: None,
        }),
        MessageKind::Offer => Message::Offer(ContractOffer {
            id: None,
            provider_pid: p,
            consumer_pid: Some(c),
            offer,
            callback_address: None,
        }),
        MessageKind::Agreement => Message::Agreement(ContractAgreement {
            id: None,
            provider_pid: p,
            consumer_pid: c,
            agreement: Agreement {
                id: "urn:agreement:1".parse().unwrap(),
                target: offer.target.clone(),
                assigner: PROVIDER.parse().unwrap(),
                assignee: CONSUMER.parse().unwrap(),
                timestamp: Timestamp::from_unix_millis(0),
                profile: vec![],
                permission: offer.permission,
                prohibition: vec![],
                obligation: vec![],
            },
        }),
        MessageKind::Verification => {
            Message::Verification(AgreementVerification { id: None, provider_pid: p, consumer_pid: c })
        }
        MessageKind::Accepted | MessageKind::Finalized => Message::Event(NegotiationEvent {
            id: None,
            provider_pid: p,
            consumer_pid: c,
            event: if kind == MessageKind::Accepted { EventType::Accepted } else { EventType::Finalized },
        }),
        MessageKind::Termination => Message::Termination(NegotiationTermination {
            id: None,
            provider_pid: p,
            consumer_pid: c,
            code: None,
            reason: vec![],
        }),
    }
}

fn with_ctx<T>(role: Role, f: impl FnOnce(&Ctx<'_>) -> T) -> T {
    let local = match role {
        Role::Provider => PROVIDER,
        Role::Consumer => CONSUMER,
    }
    .parse()
    .unwrap();
    f(&Ctx { now: Timestamp::from_unix_millis(1_000), entropy: [1; 32], local: &local, callbacks: &|_| true })
}

#[test]
fn every_received_message_in_every_state() {
    let mut accepted = 0;
    for role in Role::ALL {
        let peer = Participant::authenticated(
            match role {
                Role::Provider => CONSUMER,
                Role::Consumer => PROVIDER,
            }
            .parse()
            .unwrap(),
        );
        for state in State::ALL {
            for kind in MessageKind::ALL {
                let n = stored(role, state);
                let result = with_ctx(role, |ctx| {
                    receive(Some(&n), Inbound { from: &peer, message: message(kind) }, ctx)
                });
                let row = lookup(role, Some(state), Cause::Received(kind));
                let case = format!("{role} in {state} receives {kind}");
                match (row, result) {
                    (Some(to), Ok(step)) => {
                        accepted += 1;
                        let first = step.transitions()[0];
                        assert_eq!((first.from, first.to), (Some(state), to), "{case}");
                        assert_eq!(step.next().revision(), n.revision() + 1, "{case}");
                        let committed = step.persisted();
                        let reply = committed.reply().expect("a received message is acknowledged");
                        assert_eq!(reply.status(), 200, "{case}");
                        assert!(
                            reply.body().contains(&format!("\"state\":\"{to}\"")),
                            "{case}: {}",
                            reply.body()
                        );
                    }
                    (None, Err(refusal)) => {
                        let expected = if kind.sender() == Some(role) {
                            "process.direction"
                        } else if state.is_terminal() {
                            "process.terminal"
                        } else {
                            "process.transition"
                        };
                        assert_eq!(refusal.code().as_str(), expected, "{case}: {refusal}");
                        assert_eq!(refusal.status(), 400, "{case}");
                    }
                    (Some(_), Err(refusal)) => panic!("{case}: refused but in the table: {refusal}"),
                    (None, Ok(_)) => panic!("{case}: accepted but not in the table"),
                }
            }
        }
    }
    let received_rows =
        TABLE.iter().filter(|r| r.from.is_some() && matches!(r.cause, Cause::Received(_))).count();
    assert_eq!(accepted, received_rows, "every received row is reachable");
}

#[test]
fn decisions_exist_exactly_where_the_table_lets_a_party_send() {
    for role in Role::ALL {
        for state in State::ALL {
            let n = stored(role, state);
            let sends: Vec<_> = TABLE
                .iter()
                .filter(|r| r.role == role && r.from == Some(state))
                .filter_map(|r| match r.cause {
                    Cause::Sent(k) if k != MessageKind::Termination => Some(k),
                    _ => None,
                })
                .collect();
            let pending = n.pending();
            let expected: &[MessageKind] = match pending {
                None => &[],
                Some(Pending::Request(_)) => &[MessageKind::Offer, MessageKind::Agreement],
                Some(Pending::Accepted(_)) => &[MessageKind::Agreement],
                Some(Pending::Offer(_)) => &[MessageKind::Request, MessageKind::Accepted],
                Some(Pending::Agreement(_)) => &[MessageKind::Verification],
                Some(Pending::Verified(_)) => &[MessageKind::Finalized],
                Some(_) => unreachable!(),
            };
            assert_eq!(sends, expected, "{role} in {state}");
        }
    }
}

#[test]
fn termination_is_sent_from_every_non_terminal_state_only() {
    for role in Role::ALL {
        for state in State::ALL {
            let n = stored(role, state);
            let result = with_ctx(role, |ctx| n.terminate(Reason::none(), ctx));
            match result {
                Ok(step) => {
                    assert!(!state.is_terminal(), "{role} in {state}");
                    assert_eq!(step.next().state(), State::Terminated);
                    let committed = step.persisted();
                    let out = committed.outbound().unwrap();
                    assert_eq!(out.kind(), MessageKind::Termination);
                    assert!(out.url().ends_with("/termination"), "{}", out.url());
                }
                Err(refusal) => {
                    assert!(state.is_terminal(), "{role} in {state}: {refusal}");
                    assert_eq!(refusal.code().as_str(), "process.terminal");
                }
            }
        }
    }
}

#[test]
fn only_the_two_initial_messages_start_a_negotiation() {
    for role in Role::ALL {
        let peer = Participant::authenticated(CONSUMER.parse().unwrap());
        for kind in MessageKind::ALL {
            let result =
                with_ctx(role, |ctx| receive(None, Inbound { from: &peer, message: message(kind) }, ctx));
            // `message` always carries both pids: nothing here starts a negotiation.
            assert_eq!(result.unwrap_err().code().as_str(), "process.unknown", "{kind}");
        }
    }
    assert_eq!(
        TABLE.iter().filter(|r| r.from.is_none()).count(),
        4,
        "request and offer, each sent by one role and received by the other"
    );
}
