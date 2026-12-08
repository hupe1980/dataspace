//! The transition table, transcribed from the state machine of `[DSP §9.1.3]` and the
//! message types of `[DSP §9.2]`.

use super::{Cause, MessageKind as K, Role, State};

/// One allowed transition: `role` in state `from` (`None`: no transfer yet) moves to `to`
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
use State::{Completed, Requested, Started, Suspended, Terminated};

/// A message either side may send: four rows, sent and received by each role.
macro_rules! either {
    ($kind:expr, $from:expr, $to:expr) => {
        [
            row(P, Some($from), In($kind), $to),
            row(P, Some($from), Out($kind), $to),
            row(C, Some($from), In($kind), $to),
            row(C, Some($from), Out($kind), $to),
        ]
    };
}

// Evaluated at compile time: an index out of bounds is a build error, not a panic.
#[allow(clippy::indexing_slicing)]
const fn flatten<const N: usize>(groups: [[Row; 4]; N], first: [Row; 4]) -> [Row; 28] {
    let mut out = [first[0]; 28];
    let mut i = 0;
    while i < 4 {
        out[i] = first[i];
        i += 1;
    }
    let mut g = 0;
    while g < N {
        let mut j = 0;
        while j < 4 {
            out[4 + g * 4 + j] = groups[g][j];
            j += 1;
        }
        g += 1;
    }
    out
}

const ROWS: [Row; 28] = flatten(
    [
        either!(K::Suspension, Started, Suspended),
        either!(K::Start, Suspended, Started),
        either!(K::Completion, Started, Completed),
        either!(K::Termination, Requested, Terminated),
        either!(K::Termination, Started, Terminated),
        either!(K::Termination, Suspended, Terminated),
    ],
    [
        // The consumer requests, the provider starts.
        row(C, None, Out(K::Request), Requested),
        row(P, None, In(K::Request), Requested),
        row(P, Some(Requested), Out(K::Start), Started),
        row(C, Some(Requested), In(K::Start), Started),
    ],
);

/// Every allowed transition of both roles. A step outside it is refused.
pub static TABLE: [Row; 28] = ROWS;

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

    #[test]
    fn both_roles_see_the_same_machine() {
        for r in &TABLE {
            let mirror = match r.cause {
                Cause::Received(k) => Cause::Sent(k),
                Cause::Sent(k) => Cause::Received(k),
            };
            assert_eq!(lookup(r.role.peer(), r.from, mirror), Some(r.to), "{r:?}");
        }
    }
}
