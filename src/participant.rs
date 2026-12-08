//! The authenticated sender of a message.

use crate::id::ParticipantId;

/// A participant the caller has authenticated, by whatever means its dataspace uses (for
/// example a DCP self-issued token).
///
/// [`Participant::authenticated`] is the only way to make one, so every call that takes a
/// `Participant` is a call the caller vouches for. A negotiation is bound to the participant
/// that started it; a message from anyone else is refused as if the negotiation did not
/// exist `[DSP §8.1.2.3]`.
///
/// ```compile_fail,E0451
/// use dataspace::{Participant, id::ParticipantId};
/// let id: ParticipantId = "did:web:provider.example".parse().unwrap();
/// let p = Participant { id }; // fields are private: authenticate first
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Participant {
    id: ParticipantId,
}

impl Participant {
    /// The participant whose identity the caller has verified as `id`.
    pub fn authenticated(id: ParticipantId) -> Self {
        Self { id }
    }

    /// The verified identity.
    pub fn id(&self) -> &ParticipantId {
        &self.id
    }
}
