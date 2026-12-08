//! Every role × state × message against the transfer table: accepted exactly where it has a
//! row, refused with the code and status the table implies everywhere else.

mod common;

use common::{CPID, PPID, peer_of, provider_address, stored_transfer, with_ctx};
use dataspace::Reason;
use dataspace::transfer::{
    Cause, Inbound, Message, MessageKind, Role, State, TABLE, TransferCompletion, TransferNotice,
    TransferStart, lookup, receive,
};

/// A message for the stored transfer; `None` for a request, which only starts one.
fn message(kind: MessageKind) -> Option<Message> {
    let (p, c) = (PPID.parse().unwrap(), CPID.parse().unwrap());
    let notice = || TransferNotice {
        id: None,
        provider_pid: PPID.parse().unwrap(),
        consumer_pid: CPID.parse().unwrap(),
        code: None,
        reason: vec![],
    };
    Some(match kind {
        MessageKind::Request => return None,
        MessageKind::Start => Message::Start(TransferStart {
            id: None,
            provider_pid: p,
            consumer_pid: c,
            data_address: Some(provider_address()),
        }),
        MessageKind::Suspension => Message::Suspension(notice()),
        MessageKind::Completion => {
            Message::Completion(TransferCompletion { id: None, provider_pid: p, consumer_pid: c })
        }
        MessageKind::Termination => Message::Termination(notice()),
    })
}

#[test]
fn every_received_message_in_every_state() {
    let mut accepted = 0;
    for role in Role::ALL {
        for state in State::ALL {
            for kind in MessageKind::ALL {
                let Some(m) = message(kind) else { continue };
                let t = stored_transfer(role, state);
                let peer = peer_of(role);
                let result = with_ctx(role, |ctx| {
                    receive(Some(&t), Inbound { from: &peer, message: m, negotiation: None }, ctx)
                });
                let row = lookup(role, Some(state), Cause::Received(kind));
                let case = format!("{role} in {state} receives {kind}");
                match (row, result) {
                    (Some(to), Ok(step)) => {
                        accepted += 1;
                        let first = step.transitions()[0];
                        assert_eq!((first.from, first.to), (Some(state), to), "{case}");
                        assert_eq!(step.next().revision(), t.revision() + 1, "{case}");
                        assert_eq!(step.next().suspension().is_some(), to == State::Suspended, "{case}");
                        let committed = step.persisted();
                        let reply = committed.reply().expect("a received message is acknowledged");
                        assert_eq!(reply.status(), 200, "{case}");
                        assert!(
                            reply.body().contains(&format!("\"state\":\"{to}\"")),
                            "{case}: {}",
                            reply.body()
                        );
                        assert!(reply.body().contains("\"TransferProcess\""), "{case}");
                    }
                    (None, Err(refusal)) => {
                        let expected =
                            if state.is_terminal() { "process.terminal" } else { "process.transition" };
                        assert_eq!(refusal.code().as_str(), expected, "{case}: {refusal}");
                        assert_eq!(refusal.status(), 400, "{case}");
                        assert!(
                            refusal.spec().section().starts_with('9')
                                || refusal.spec().section().starts_with("10"),
                            "{case}: {refusal}"
                        );
                        assert!(refusal.peer_reply().body().contains("\"TransferError\""), "{case}");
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
fn every_local_action_in_every_state() {
    for role in Role::ALL {
        for state in State::ALL {
            let t = stored_transfer(role, state);
            let actions: [(MessageKind, Result<dataspace::transfer::Step, dataspace::Refusal>); 4] =
                with_ctx(role, |ctx| {
                    [
                        (MessageKind::Suspension, t.suspend(Reason::none(), ctx)),
                        (MessageKind::Start, t.resume(None, ctx)),
                        (MessageKind::Completion, t.complete(ctx)),
                        (MessageKind::Termination, t.terminate(Reason::none(), ctx)),
                    ]
                });
            for (kind, result) in actions {
                let case = format!("{role} in {state} sends {kind}");
                // A resume is a start from SUSPENDED only; the provider's first start is its decision.
                let row = lookup(role, Some(state), Cause::Sent(kind))
                    .filter(|_| kind != MessageKind::Start || state == State::Suspended);
                match (row, result) {
                    (Some(to), Ok(step)) => {
                        assert_eq!(step.next().state(), to, "{case}");
                        let committed = step.persisted();
                        let out = committed.outbound().expect("a message to send");
                        assert_eq!(out.kind(), kind, "{case}");
                        let pid = if role == Role::Provider { CPID } else { PPID };
                        assert!(
                            out.url().ends_with(&format!("/transfers/{pid}/{kind}")),
                            "{case}: {}",
                            out.url()
                        );
                    }
                    (None, Err(refusal)) => {
                        let expected =
                            if state.is_terminal() { "process.terminal" } else { "process.transition" };
                        assert_eq!(refusal.code().as_str(), expected, "{case}: {refusal}");
                    }
                    (Some(_), Err(refusal)) => panic!("{case}: refused but in the table: {refusal}"),
                    (None, Ok(_)) => panic!("{case}: allowed but not in the table"),
                }
            }
        }
    }
}

#[test]
fn only_a_request_starts_a_transfer() {
    for role in Role::ALL {
        for kind in MessageKind::ALL {
            let Some(m) = message(kind) else { continue };
            let peer = peer_of(role);
            let result = with_ctx(role, |ctx| {
                receive(None, Inbound { from: &peer, message: m, negotiation: None }, ctx)
            });
            assert_eq!(result.unwrap_err().code().as_str(), "process.unknown", "{kind}");
        }
    }
    assert_eq!(TABLE.iter().filter(|r| r.from.is_none()).count(), 2, "the request, sent and received");
}

#[test]
fn a_consumer_never_receives_a_request() {
    let t = stored_transfer(Role::Consumer, State::Requested);
    let body = dataspace::transfer::Message::Request(dataspace::transfer::TransferRequest {
        id: None,
        consumer_pid: CPID.parse().unwrap(),
        agreement_id: common::AGREEMENT.parse().unwrap(),
        format: "HttpData-PULL".into(),
        data_address: None,
        callback_address: "https://provider.example/cb".parse().unwrap(),
    });
    let peer = peer_of(Role::Consumer);
    let r = with_ctx(Role::Consumer, |ctx| {
        receive(Some(&t), Inbound { from: &peer, message: body, negotiation: None }, ctx)
    })
    .unwrap_err();
    assert_eq!(r.code().as_str(), "process.direction");
}

#[test]
fn a_consumer_refuses_a_pull_start_without_an_address() {
    let t = stored_transfer(Role::Consumer, State::Requested);
    let start = Message::Start(TransferStart {
        id: None,
        provider_pid: PPID.parse().unwrap(),
        consumer_pid: CPID.parse().unwrap(),
        data_address: None,
    });
    let peer = peer_of(Role::Consumer);
    let r = with_ctx(Role::Consumer, |ctx| {
        receive(Some(&t), Inbound { from: &peer, message: start, negotiation: None }, ctx)
    })
    .unwrap_err();
    assert_eq!(
        (r.code().as_str(), r.path(), r.spec().section()),
        ("decode.field", Some("/dataAddress"), "9.2.2")
    );
}
