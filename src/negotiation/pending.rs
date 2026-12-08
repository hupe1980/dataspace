//! Decisions: the states in which a party must judge before the negotiation can go on.
//!
//! A decision is read from the stored negotiation with [`Negotiation::pending`], possibly
//! long after the message arrived, and is consumed by its exit. Its step's revision is the
//! stored revision plus one, so a store that compares and swaps on the revision saves only
//! the first of two decisions taken on the same stored value.

use alloc::format;

use super::machine::{act, halves};
use super::{Ctx, MessageKind, Negotiation, Reason, Role, State, Step};
use crate::id::AgreementId;
use crate::policy::{Agreement, MessageOffer};
use crate::refusal::{Code, Refusal, clause};

/// A decision this party owes.
#[derive(Debug)]
#[non_exhaustive]
pub enum Pending<'a> {
    /// Provider in REQUESTED: agree, counter or terminate.
    Request(RequestDecision<'a>),
    /// Provider in ACCEPTED: the consumer accepted the provider's offer; agree or terminate.
    Accepted(AcceptedDecision<'a>),
    /// Consumer in OFFERED: accept, counter or terminate.
    Offer(OfferDecision<'a>),
    /// Consumer in AGREED: verify or terminate.
    Agreement(AgreementDecision<'a>),
    /// Provider in VERIFIED: the consumer verified the agreement; finalize or terminate.
    Verified(VerifiedDecision<'a>),
}

impl Negotiation {
    /// The decision this party owes in the current state, if any.
    pub fn pending(&self) -> Option<Pending<'_>> {
        Some(match (self.role, self.state) {
            (Role::Provider, State::Requested) => Pending::Request(RequestDecision { n: self }),
            (Role::Provider, State::Accepted) => Pending::Accepted(AcceptedDecision { n: self }),
            (Role::Consumer, State::Offered) if self.provider_pid.is_some() => {
                Pending::Offer(OfferDecision { n: self })
            }
            (Role::Consumer, State::Agreed) => {
                Pending::Agreement(AgreementDecision { n: self, agreement: self.agreement.as_ref()? })
            }
            (Role::Provider, State::Verified) => {
                Pending::Verified(VerifiedDecision { n: self, agreement: self.agreement.as_ref()? })
            }
            _ => return None,
        })
    }
}

fn agreement_from(n: &Negotiation, offer: &MessageOffer, ctx: &Ctx<'_>) -> Agreement {
    let (_, id) = halves(&ctx.entropy);
    Agreement {
        id: AgreementId::minted(id),
        target: offer.target.clone(),
        assigner: ctx.local.clone(),
        assignee: n.counterparty.clone(),
        timestamp: ctx.now,
        profile: offer.profile.clone(),
        permission: offer.permission.clone(),
        prohibition: offer.prohibition.clone(),
        obligation: offer.obligation.clone(),
    }
}

/// The provider's answer to a consumer's request.
#[derive(Debug)]
pub struct RequestDecision<'a> {
    n: &'a Negotiation,
}

impl RequestDecision<'_> {
    /// The offer the consumer requested.
    pub fn offer(&self) -> &MessageOffer {
        &self.n.offer
    }

    /// Agrees, to `authoritative`: the provider's own copy of the offer, from its catalogue,
    /// never the consumer's copy. AGREED, with the agreement to send.
    ///
    /// The requested offer must have the same id and the same [terms](MessageOffer::terms):
    /// rules and constraints may be listed in another order, nothing may be added, dropped
    /// or changed.
    ///
    /// # Errors
    ///
    /// `negotiation.offer-mismatch` naming the first difference.
    pub fn agree(self, authoritative: &MessageOffer, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        let requested = &self.n.offer;
        if requested.id != authoritative.id {
            return Err(Refusal::new(
                Code::OfferMismatch,
                format!("the request names offer `{}`, not `{}`", requested.id, authoritative.id),
            )
            .at("/offer/@id")
            .citing(clause::REQUEST));
        }
        if let Some(d) = requested.terms().diff(&authoritative.terms()) {
            return Err(Refusal::new(
                Code::OfferMismatch,
                format!(
                    "the requested offer has other terms than offer `{}`: {}",
                    authoritative.id,
                    d.between("the request", "the authoritative offer")
                ),
            )
            .at(format!("/offer/{}", d.part().as_str()))
            .citing(clause::REQUEST));
        }
        let agreement = agreement_from(self.n, authoritative, ctx);
        act(self.n, MessageKind::Agreement, ctx, |n| {
            n.agreement = Some(agreement);
        })
    }

    /// Answers with another offer. OFFERED.
    ///
    /// # Errors
    ///
    /// `decode.field` when the offer has neither a permission nor a prohibition.
    pub fn counter(self, offer: MessageOffer, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        counter(self.n, offer, MessageKind::Offer, ctx)
    }

    /// Ends the negotiation. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Negotiation::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.n.terminate(reason, ctx)
    }
}

fn counter(n: &Negotiation, offer: MessageOffer, kind: MessageKind, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
    if offer.permission.is_empty() && offer.prohibition.is_empty() {
        return Err(
            Refusal::new(Code::Field, "an offer needs at least one permission or prohibition").at("/offer")
        );
    }
    act(n, kind, ctx, |next| {
        next.offer = offer;
        next.offered_by = next.role;
    })
}

/// The provider's answer to the consumer's acceptance of the provider's own offer.
#[derive(Debug)]
pub struct AcceptedDecision<'a> {
    n: &'a Negotiation,
}

impl AcceptedDecision<'_> {
    /// The provider's offer the consumer accepted.
    pub fn offer(&self) -> &MessageOffer {
        &self.n.offer
    }

    /// Agrees to it. AGREED, with the agreement to send.
    ///
    /// # Errors
    ///
    /// None in practice; the signature matches the other exits.
    pub fn agree(self, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        let agreement = agreement_from(self.n, &self.n.offer, ctx);
        act(self.n, MessageKind::Agreement, ctx, |n| {
            n.agreement = Some(agreement);
        })
    }

    /// Ends the negotiation. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Negotiation::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.n.terminate(reason, ctx)
    }
}

/// The consumer's answer to a provider's offer.
#[derive(Debug)]
pub struct OfferDecision<'a> {
    n: &'a Negotiation,
}

impl OfferDecision<'_> {
    /// The provider's offer.
    pub fn offer(&self) -> &MessageOffer {
        &self.n.offer
    }

    /// Accepts it. ACCEPTED, with the event to send.
    ///
    /// # Errors
    ///
    /// None in practice; the signature matches the other exits.
    pub fn accept(self, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        act(self.n, MessageKind::Accepted, ctx, |_| {})
    }

    /// Answers with a request for other terms. REQUESTED.
    ///
    /// # Errors
    ///
    /// `decode.field` when the offer has neither a permission nor a prohibition.
    pub fn counter(self, offer: MessageOffer, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        counter(self.n, offer, MessageKind::Request, ctx)
    }

    /// Ends the negotiation. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Negotiation::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.n.terminate(reason, ctx)
    }
}

/// The consumer's answer to the provider's agreement.
#[derive(Debug)]
pub struct AgreementDecision<'a> {
    n: &'a Negotiation,
    agreement: &'a Agreement,
}

impl AgreementDecision<'_> {
    /// The agreement the provider sent.
    pub fn agreement(&self) -> &Agreement {
        self.agreement
    }

    /// Verifies it. VERIFIED, with the verification to send.
    ///
    /// # Errors
    ///
    /// None in practice; the signature matches the other exits.
    pub fn verify(self, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        act(self.n, MessageKind::Verification, ctx, |_| {})
    }

    /// Ends the negotiation. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Negotiation::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.n.terminate(reason, ctx)
    }
}

/// The provider's answer to the consumer's verification: the last chance to stop before the
/// agreement is final, for a provider that cannot serve it after all.
#[derive(Debug)]
pub struct VerifiedDecision<'a> {
    n: &'a Negotiation,
    agreement: &'a Agreement,
}

impl VerifiedDecision<'_> {
    /// The agreement the consumer verified.
    pub fn agreement(&self) -> &Agreement {
        self.agreement
    }

    /// Finalizes it. FINALIZED, with the event to send: transfers may start.
    ///
    /// # Errors
    ///
    /// None in practice; the signature matches the other exits.
    pub fn finalize(self, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        act(self.n, MessageKind::Finalized, ctx, |_| {})
    }

    /// Ends the negotiation. TERMINATED.
    ///
    /// # Errors
    ///
    /// As [`Negotiation::terminate`].
    pub fn terminate(self, reason: Reason, ctx: &Ctx<'_>) -> Result<Step, Refusal> {
        self.n.terminate(reason, ctx)
    }
}
