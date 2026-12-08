+++
title = "Policies"
description = "Ask an agreement whether it permits an action: permit, deny or unknown, and why."
weight = 25
+++

An offer or agreement is an ODRL policy: permissions, prohibitions and obligations, each with an
action and constraints. dataspace reads every term the 2025-1 profile defines and answers one
question about it: **does this policy permit this action, for what I know right now?**

## Evaluating

{% <rust> %}
```rust
# use dataspace::policy::{Agreement, Constraint, Explanation, Operator, Rule};
# use dataspace::Timestamp;
# fn go_ahead(duties: Vec<Rule>) {
#     assert!(duties.is_empty());
# }
# fn refuse(why: Explanation) {
#     panic!("{why}");
# }
# let now = Timestamp::from_unix_millis(1_767_225_600_000);
# let agreement = Agreement {
#     id: "urn:agreement:1".parse()?,
#     target: "urn:dataset:weather".parse()?,
#     assigner: "did:web:provider.example".parse()?,
#     assignee: "did:web:consumer.example".parse()?,
#     timestamp: now,
#     profile: vec![],
#     permission: vec![
#         Rule::new("use")
#             .constrained(Constraint::atomic("purpose", Operator::Eq, "research"))
#             .constrained(Constraint::atomic("membership", Operator::IsAnyOf, "gold")),
#     ],
#     prohibition: vec![],
#     obligation: vec![],
# };
use dataspace::policy::{Facts, Verdict};

let facts = Facts::at(now)                              // the `dateTime` left operand
    .with("purpose", "research")
    .with_set("membership", ["gold", "eu"]);

match agreement.terms().evaluate("use", &facts) {
    Verdict::Permit { duties } => go_ahead(duties),     // the duties that come with it
    Verdict::Deny(why) => refuse(why),                  // at /prohibition/0: the prohibition of `use` holds
    Verdict::Unknown(why) => refuse(why),               // at /permission/0/constraint/1: no fact for `region`
}
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

There are three answers, and **unknown is never a permit**. A constraint is unknown when:

- its left operand has no fact — you did not say what the purpose is;
- its operator needs an ontology: `isA`, `hasPart`, `isPartOf`, `term-lteq`;
- the values do not compare: ordering two words, a datatype such as `xsd:duration`, a set
  compared with `eq`;
- the policy conforms to a profile you have not declared with `Facts::understanding(…)`
  (`[ODRL-IM §3.2]`: a processor that does not understand a profile stops).

Every verdict says where in the policy it was decided, as a JSON pointer, and what was decided
there. Its `Display` is a sentence for your log.

## How a verdict is reached

- **Rules apply by action.** A rule applies when its action is the one you ask about;
  `use`, `odrl:use` and the ODRL IRI are one action. A **prohibition** of `use` applies to every
  action; a **permission** of `use` permits `use` and nothing else.
- **A prohibition that holds denies** — even beside a permission that holds. That is ODRL's
  default conflict strategy, `invalid` `[ODRL-IM §2.10]`, and the 2025-1 profile has no other.
  A prohibition that *might* hold makes the answer unknown.
- **No permission holds**: deny, naming the first constraint that failed.
- **Constraints have three values**: `and` is false on any false, `or` true on any true, `xone`
  false when two hold, `andSequence` stops at the first operand that does not hold.
- **Comparisons are typed by the right operand**: `xsd:dateTime` compares instants (offsets
  count), the numeric XSD types compare numbers, plain literals compare as text for `eq` and
  `neq` and as numbers for ordering when both are decimal numbers. `isAnyOf`, `isNoneOf` and
  `isAllOf` compare sets.
- **Duties are reported, not judged.** A permit lists the duties of the permissions that granted
  it and the policy's obligations; whether they will be fulfilled is yours to track.

## Duties

A permission can come with duties — "use, and delete it within 30 days":

{% <rust> %}
```rust
# use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
# let (id, dataset) = ("urn:offer:weather".parse()?, "urn:dataset:weather".parse()?);
# let deadline = Constraint::atomic("elapsedTime", Operator::Lteq, "P30D");
let offer = MessageOffer::new(id, dataset)
    .permit(Rule::new("use").with_duty(Rule::new("delete").constrained(deadline)));
# assert_eq!(offer.permission.len(), 1);
# Ok::<(), Box<dyn std::error::Error>>(())
```
{% </rust> %}

Duties are part of the terms: an agreement that drops, adds or changes one differs from the
offer, and the consumer refuses it (`negotiation.agreement-mismatch`).

## What a policy may not say

The decoder refuses ODRL properties that are not in the 2025-1 context but would change what a
policy grants, rather than drop them — on the other side an ODRL engine might honour them:

| Property | Where |
|---|---|
| `inheritFrom`, `conflict`, `remedy`, `consequence`, `refinement` | anywhere in a policy |
| `unit`, `dataType`, `status`, `rightOperandReference` | anywhere, usually on a constraint |
| `assignee`, `assigner` | on a rule; the policy names its parties |
| `duty` | on a prohibition, an obligation or a duty: only a permission has duties |

Each is `decode.field` with the path of the property.
