//! The transition table, transcribed from the state machine of `[DSP §7.1.2]` and the
//! message types of `[DSP §7.2]`.

use super::{Cause, MessageKind as K, Role, State};

/// One allowed transition: `role` in state `from` (`None`: no negotiation yet) moves to `to`
/// when it receives or sends a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Row {
    /// Whose state machine.
    pub role: Role,
    /// The state before.
    pub from: Option<State>,
    /// The message received or sent.
    pub cause: Cause,
    /// The state after.
    pub to: State,
}

const fn row(role: Role, from: Option<State>, cause: Cause, to: State) -> Row {
    Row { role, from, cause, to }
}

const P: Role = Role::Provider;
const C: Role = Role::Consumer;
use Cause::{Received as In, Sent as Out};
use State::{Accepted, Agreed, Finalized, Offered, Requested, Terminated, Verified};

macro_rules! terminations {
    ($($from:ident),*) => {
        [$(
            row(P, Some($from), In(K::Termination), Terminated),
            row(P, Some($from), Out(K::Termination), Terminated),
            row(C, Some($from), In(K::Termination), Terminated),
            row(C, Some($from), Out(K::Termination), Terminated),
        )*]
    };
}

const PROTOCOL: [Row; 18] = [
    // Provider
    row(P, None, In(K::Request), Requested),
    row(P, None, Out(K::Offer), Offered),
    row(P, Some(Requested), Out(K::Offer), Offered),
    row(P, Some(Requested), Out(K::Agreement), Agreed),
    row(P, Some(Offered), In(K::Request), Requested),
    row(P, Some(Offered), In(K::Accepted), Accepted),
    row(P, Some(Accepted), Out(K::Agreement), Agreed),
    row(P, Some(Agreed), In(K::Verification), Verified),
    row(P, Some(Verified), Out(K::Finalized), Finalized),
    // Consumer
    row(C, None, Out(K::Request), Requested),
    row(C, None, In(K::Offer), Offered),
    row(C, Some(Requested), In(K::Offer), Offered),
    row(C, Some(Requested), In(K::Agreement), Agreed),
    row(C, Some(Offered), Out(K::Request), Requested),
    row(C, Some(Offered), Out(K::Accepted), Accepted),
    row(C, Some(Accepted), In(K::Agreement), Agreed),
    row(C, Some(Agreed), Out(K::Verification), Verified),
    row(C, Some(Verified), In(K::Finalized), Finalized),
];

const TERMINATIONS: [Row; 20] = terminations!(Requested, Offered, Accepted, Agreed, Verified);

// Evaluated at compile time: an index out of bounds is a build error, not a panic.
#[allow(clippy::indexing_slicing)]
const fn concat() -> [Row; 38] {
    let mut out = [PROTOCOL[0]; 38];
    let mut i = 0;
    while i < PROTOCOL.len() {
        out[i] = PROTOCOL[i];
        i += 1;
    }
    let mut j = 0;
    while j < TERMINATIONS.len() {
        out[PROTOCOL.len() + j] = TERMINATIONS[j];
        j += 1;
    }
    out
}

/// Every allowed transition of both roles. A step outside it is refused.
pub static TABLE: [Row; 38] = concat();

/// Where `role` goes from `from` on `cause`, or `None` when the table has no such row.
pub fn lookup(role: Role, from: Option<State>, cause: Cause) -> Option<State> {
    TABLE.iter().find(|r| r.role == role && r.from == from && r.cause == cause).map(|r| r.to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_unique_and_never_leave_a_terminal_state() {
        for (i, a) in TABLE.iter().enumerate() {
            assert!(a.from.is_none_or(|s| !s.is_terminal()), "{a:?}");
            for b in TABLE.iter().skip(i + 1) {
                assert!((a.role, a.from, a.cause) != (b.role, b.from, b.cause), "{a:?} twice");
            }
        }
    }

    #[test]
    fn every_received_message_is_sent_by_the_peer() {
        for r in &TABLE {
            if let Cause::Received(kind) = r.cause {
                assert_ne!(kind.sender(), Some(r.role), "{r:?}");
            }
            if let Cause::Sent(kind) = r.cause {
                assert_ne!(kind.sender(), Some(r.role.peer()), "{r:?}");
            }
        }
    }
}
