//! The one decision of a transfer: the provider starts a requested transfer, or refuses it.

use super::machine::{act, check_start_address};
use super::{Ctx, DataAddress, MessageKind, Reason, Role, State, Step, Transfer};
use crate::id::{AgreementId, DatasetId};
use crate::refusal::Refusal;

/// A decision this party owes.
#[derive(Debug)]
#[non_exhaustive]
pub enum Pending<'a> {
    /// Provider in REQUESTED: start or terminate.
    Request(StartDecision<'a>),
}

impl Transfer {
    /// The decision this party owes in the current state, if any.
    pub fn pending(&self) -> Option<Pending<'_>> {
        match (self.role, self.state) {
            (Role::Provider, State::Requested) => Some(Pending::Request(StartDecision { t: self })),
            _ => None,
        }
    }
}

/// The provider's answer to a transfer request.
#[derive(Debug)]
pub struct StartDecision<'a> {
    t: &'a Transfer,
}

impl StartDecision<'_> {
    /// The dataset, from the agreement.
    pub fn target(&self) -> &DatasetId {
        &self.t.target
    }

    /// The agreement the transfer is under.
    pub fn agreement_id(&self) -> &AgreementId {
        &self.t.agreement_id
    }

    /// The format the consumer asked for.
    pub fn format(&self) -> &str {
        &self.t.format
    }

    /// For a push transfer, where the consumer wants the data.
    pub fn data_address(&self) -> Option<&DataAddress> {
        self.t.data_address.as_ref()
    }

    /// Starts the transfer `[DSP §9.2.2]`. STARTED, with the start message to send.
    ///
    /// A pull transfer needs `data_address`: where and with which token the consumer reads
    /// the data. A push transfer takes `None`: the consumer's request gave the address.
    ///
    /// # Errors
    ///
    /// `decode.field` when the address is missing for pull or given for push.
    pub fn start(self, data_address: Option<DataAddress>, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        check_start_address(self.t, data_address.as_ref())?;
        act(self.t, MessageKind::Start, ctx, |t| {
            if data_address.is_some() {
                t.data_address = data_address;
            }
        })
    }

    /// Refuses the transfer. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Transfer::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.t.terminate(reason, ctx)
    }
}
