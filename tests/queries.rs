//! `GET /negotiations/:pid` and `GET /transfers/:pid`: the state for the counterparty, the
//! unknown-process 404 for anyone else `[DSP §8.2.1, §10.2.1]`.

mod common;

use common::{peer_of, stored, stored_transfer};
use dataspace::{Code, Participant, Role, negotiation, transfer};

#[test]
fn the_counterparty_reads_the_state() {
    for role in Role::ALL {
        let n = stored(role, negotiation::State::Agreed);
        let reply = negotiation::query(Some(&n), &peer_of(role)).unwrap();
        assert_eq!(reply.status(), 200);
        assert!(
            reply.body().contains("\"ContractNegotiation\"") && reply.body().contains("\"state\":\"AGREED\"")
        );

        let t = stored_transfer(role, transfer::State::Suspended);
        let reply = transfer::query(Some(&t), &peer_of(role)).unwrap();
        assert_eq!(reply.status(), 200);
        assert!(
            reply.body().contains("\"TransferProcess\"") && reply.body().contains("\"state\":\"SUSPENDED\"")
        );
    }
}

#[test]
fn anyone_else_reads_the_unknown_answer() {
    let stranger = Participant::authenticated("did:web:stranger.example".parse().unwrap());
    let n = stored(Role::Provider, negotiation::State::Finalized);
    let not_owner = negotiation::query(Some(&n), &stranger).unwrap_err();
    let unknown = negotiation::query(None, &stranger).unwrap_err();
    assert_eq!((not_owner.code(), unknown.code()), (Code::NotOwner, Code::Unknown));
    assert_eq!(not_owner.peer_reply(), unknown.peer_reply());
    assert_eq!(unknown.peer_reply().status(), 404);
    assert_eq!(unknown.spec().section(), "8.2.1");

    let t = stored_transfer(Role::Provider, transfer::State::Started);
    let not_owner = transfer::query(Some(&t), &stranger).unwrap_err();
    let unknown = transfer::query(None, &stranger).unwrap_err();
    assert_eq!(not_owner.peer_reply(), unknown.peer_reply());
    assert!(unknown.peer_reply().body().contains("\"TransferError\""));
    assert_eq!(unknown.spec().section(), "10.2.1");
}
