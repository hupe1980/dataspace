//! ODRL 2.2 policies as the Dataspace Protocol uses them: the offer a catalog lists, the
//! offer under negotiation and the agreement that ends it — and whether one permits an action.
//!
//! These are typed values, read from and written to the compact JSON-LD form of the 2025-1
//! context `[DSP §7.2]`. Every ODRL term of the context is read, a permission's `duty`
//! included; the ODRL properties outside it that would change what a policy grants
//! (`inheritFrom`, `conflict`, `remedy`, `consequence`, `refinement`, a constraint's `unit`,
//! `dataType`, `status` or `rightOperandReference`, a rule's `assignee` or `assigner`) are
//! refused, never dropped. `==` compares values as written; to compare by meaning, compare
//! their [`Terms`].
//!
//! [`Terms::evaluate`] decides whether a policy permits an action for the [`Facts`] the
//! caller knows: permit, deny or unknown, and unknown is never a permit.
//!
//! ```
//! use dataspace::policy::{Facts, Verdict};
//! # let agreement = dataspace::policy::MessageOffer::new("urn:o".parse()?, "urn:d".parse()?).permit(dataspace::policy::Rule::new("use"));
//! # let now = dataspace::Timestamp::from_unix_millis(0);
//! let facts = Facts::at(now).with("purpose", "research").with_set("membership", ["gold"]);
//! match agreement.terms().evaluate("use", &facts) {
//!     Verdict::Permit { duties } => assert!(duties.is_empty()),   // start the transfer
//!     Verdict::Deny(why) | Verdict::Unknown(why) => panic!("{why}"),  // refuse, and log why
//! }
//! # Ok::<(), dataspace::id::IdError>(())
//! ```

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

use serde_json::{Map, Value};

mod eval;

pub use eval::{Explanation, Facts, Verdict};

use crate::id::{AgreementId, DatasetId, OfferId, ParticipantId};
use crate::refusal::Refusal;
use crate::time::Timestamp;
use crate::wire::Fields;

/// An offer as a negotiation message carries it: an `Offer` with a `target`.
///
/// ```
/// use dataspace::policy::{Constraint, MessageOffer, Operator, Rule};
/// let offer = MessageOffer::new("urn:offer:1".parse()?, "urn:dataset:1".parse()?)
///     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
/// assert_eq!(offer.permission.len(), 1);
/// # Ok::<(), dataspace::id::IdError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageOffer {
    /// `@id`.
    pub id: OfferId,
    /// The dataset the offer is for.
    pub target: DatasetId,
    /// ODRL profiles the policy conforms to.
    pub profile: Vec<String>,
    /// What is permitted.
    pub permission: Vec<Rule>,
    /// What is prohibited.
    pub prohibition: Vec<Rule>,
    /// What is required.
    pub obligation: Vec<Rule>,
}

impl MessageOffer {
    /// An offer for `target` without rules yet; add at least one permission or prohibition.
    pub fn new(id: OfferId, target: DatasetId) -> Self {
        Self {
            id,
            target,
            profile: Vec::new(),
            permission: Vec::new(),
            prohibition: Vec::new(),
            obligation: Vec::new(),
        }
    }

    /// Adds a permission.
    #[must_use]
    pub fn permit(mut self, rule: Rule) -> Self {
        self.permission.push(rule);
        self
    }

    /// Adds a prohibition.
    #[must_use]
    pub fn prohibit(mut self, rule: Rule) -> Self {
        self.prohibition.push(rule);
        self
    }

    /// Adds an obligation.
    #[must_use]
    pub fn oblige(mut self, rule: Rule) -> Self {
        self.obligation.push(rule);
        self
    }

    /// What the offer grants, to compare by meaning.
    pub fn terms(&self) -> Terms<'_> {
        Terms {
            target: &self.target,
            profile: &self.profile,
            permission: &self.permission,
            prohibition: &self.prohibition,
            obligation: &self.obligation,
        }
    }

    pub(crate) fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("Offer")?;
        let id = f.id::<OfferId>("@id")?;
        let target = f.id::<DatasetId>("target")?;
        let (profile, permission, prohibition, obligation) = body(f)?;
        Ok(Self { id, target, profile, permission, prohibition, obligation })
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@type".into(), "Offer".into());
        m.insert("@id".into(), self.id.as_str().into());
        m.insert("target".into(), self.target.as_str().into());
        write_body(&mut m, &self.profile, &self.permission, &self.prohibition, &self.obligation);
        Value::Object(m)
    }
}

/// An offer as a catalog lists it: an `Offer` without a `target`, which its dataset implies
/// `[DSP §5.3.2]`.
///
/// ```
/// use dataspace::policy::{CatalogOffer, Rule};
/// let offer = CatalogOffer::new("urn:offer:1".parse()?).permit(Rule::new("use"));
/// let message = offer.for_dataset(&"urn:dataset:1".parse()?);
/// assert_eq!(message.target.as_str(), "urn:dataset:1");
/// # Ok::<(), dataspace::id::IdError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogOffer {
    /// `@id`, unique to its dataset.
    pub id: OfferId,
    /// ODRL profiles the policy conforms to.
    pub profile: Vec<String>,
    /// What is permitted.
    pub permission: Vec<Rule>,
    /// What is prohibited.
    pub prohibition: Vec<Rule>,
    /// What is required.
    pub obligation: Vec<Rule>,
}

impl CatalogOffer {
    /// An offer without rules yet; add at least one permission or prohibition.
    pub fn new(id: OfferId) -> Self {
        Self {
            id,
            profile: Vec::new(),
            permission: Vec::new(),
            prohibition: Vec::new(),
            obligation: Vec::new(),
        }
    }

    /// Adds a permission.
    #[must_use]
    pub fn permit(mut self, rule: Rule) -> Self {
        self.permission.push(rule);
        self
    }

    /// Adds a prohibition.
    #[must_use]
    pub fn prohibit(mut self, rule: Rule) -> Self {
        self.prohibition.push(rule);
        self
    }

    /// Adds an obligation.
    #[must_use]
    pub fn oblige(mut self, rule: Rule) -> Self {
        self.obligation.push(rule);
        self
    }

    /// The offer of a negotiation message for `dataset`: the same id and rules, with the
    /// dataset as its `target`.
    pub fn for_dataset(&self, dataset: &DatasetId) -> MessageOffer {
        MessageOffer {
            id: self.id.clone(),
            target: dataset.clone(),
            profile: self.profile.clone(),
            permission: self.permission.clone(),
            prohibition: self.prohibition.clone(),
            obligation: self.obligation.clone(),
        }
    }

    pub(crate) fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("Offer")?;
        if f.get("target").is_some() {
            return Err(
                f.refuse("target", "must not be set on an offer in a catalog: its dataset is the target")
            );
        }
        let id = f.id::<OfferId>("@id")?;
        let (profile, permission, prohibition, obligation) = body(f)?;
        Ok(Self { id, profile, permission, prohibition, obligation })
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@type".into(), "Offer".into());
        m.insert("@id".into(), self.id.as_str().into());
        write_body(&mut m, &self.profile, &self.permission, &self.prohibition, &self.obligation);
        Value::Object(m)
    }
}

/// The agreement a provider sends and both parties keep `[DSP §7.2.3]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreement {
    /// `@id`, minted by the provider.
    pub id: AgreementId,
    /// The dataset the agreement is for.
    pub target: DatasetId,
    /// The party granting the rights: the provider.
    pub assigner: ParticipantId,
    /// The party receiving them: the consumer.
    pub assignee: ParticipantId,
    /// When the provider agreed. Required by the prose, although the schema omits it.
    pub timestamp: Timestamp,
    /// ODRL profiles the policy conforms to.
    pub profile: Vec<String>,
    /// What is permitted.
    pub permission: Vec<Rule>,
    /// What is prohibited.
    pub prohibition: Vec<Rule>,
    /// What is required.
    pub obligation: Vec<Rule>,
}

impl Agreement {
    /// What the agreement grants, to compare by meaning.
    pub fn terms(&self) -> Terms<'_> {
        Terms {
            target: &self.target,
            profile: &self.profile,
            permission: &self.permission,
            prohibition: &self.prohibition,
            obligation: &self.obligation,
        }
    }

    pub(crate) fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        f.type_is("Agreement")?;
        let id = f.id::<AgreementId>("@id")?;
        let target = f.id::<DatasetId>("target")?;
        let assigner = f.id::<ParticipantId>("assigner")?;
        let assignee = f.id::<ParticipantId>("assignee")?;
        let raw = f.string("timestamp")?;
        let timestamp = raw.parse::<Timestamp>().map_err(|e| f.refuse("timestamp", e))?;
        let (profile, permission, prohibition, obligation) = body(f)?;
        Ok(Self { id, target, assigner, assignee, timestamp, profile, permission, prohibition, obligation })
    }

    pub(crate) fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("@type".into(), "Agreement".into());
        m.insert("@id".into(), self.id.as_str().into());
        m.insert("target".into(), self.target.as_str().into());
        m.insert("assigner".into(), self.assigner.as_str().into());
        m.insert("assignee".into(), self.assignee.as_str().into());
        m.insert("timestamp".into(), self.timestamp.to_string().into());
        write_body(&mut m, &self.profile, &self.permission, &self.prohibition, &self.obligation);
        Value::Object(m)
    }
}

/// What a policy grants: target, profiles and rules, without the policy's own id.
///
/// Two terms are equal when they mean the same: the order of rules, of a rule's
/// constraints and of the operands of `and`, `or` and `xone` does not count; the order inside
/// `andSequence` does (ODRL 2.2 §2.5.2), and a rule listed twice is not the same as listed once.
///
/// ```
/// use dataspace::policy::{Constraint, MessageOffer, Operator, Part, Rule};
/// let purpose = Constraint::atomic("purpose", Operator::Eq, "research");
/// let region = Constraint::atomic("spatial", Operator::Eq, "EU");
/// let a = MessageOffer::new("urn:offer:1".parse()?, "urn:dataset:1".parse()?)
///     .permit(Rule::new("use").constrained(purpose.clone()).constrained(region.clone()));
/// let b = MessageOffer::new("urn:offer:1".parse()?, "urn:dataset:1".parse()?)
///     .permit(Rule::new("use").constrained(region).constrained(purpose));
/// assert_eq!(a.terms(), b.terms());
///
/// let c = b.clone().prohibit(Rule::new("distribute"));
/// let d = a.terms().diff(&c.terms()).expect("c prohibits more");
/// assert_eq!(d.part(), Part::Prohibition);
/// assert_eq!(d.to_string(), r#"prohibition: `{"action":"distribute"}` only on the right"#);
/// # Ok::<(), dataspace::id::IdError>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Terms<'a> {
    target: &'a DatasetId,
    profile: &'a [String],
    permission: &'a [Rule],
    prohibition: &'a [Rule],
    obligation: &'a [Rule],
}

impl Terms<'_> {
    /// The first place where `self` (the left) and `other` (the right) differ, or `None`
    /// when they mean the same: the target, then profiles, permissions, prohibitions and
    /// obligations, each compared as a multiset.
    pub fn diff(&self, other: &Terms<'_>) -> Option<Difference> {
        if self.target != other.target {
            return Some(Difference {
                part: Part::Target,
                left: Some(self.target.as_str().into()),
                right: Some(other.target.as_str().into()),
                shared: false,
            });
        }
        let profiles = |p: &[String]| p.to_vec();
        if let Some(d) = multiset(Part::Profile, profiles(self.profile), profiles(other.profile)) {
            return Some(d);
        }
        let rules = |r: &[Rule]| r.iter().map(Rule::canonical).collect::<Vec<_>>();
        [
            (Part::Permission, self.permission, other.permission),
            (Part::Prohibition, self.prohibition, other.prohibition),
            (Part::Obligation, self.obligation, other.obligation),
        ]
        .into_iter()
        .find_map(|(part, left, right)| multiset(part, rules(left), rules(right)))
    }
}

impl PartialEq for Terms<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.diff(other).is_none()
    }
}

impl Eq for Terms<'_> {}

/// The first item each side lists more often than the other, or `None` for equal multisets.
fn multiset(part: Part, mut left: Vec<String>, mut right: Vec<String>) -> Option<Difference> {
    left.sort_unstable();
    right.sort_unstable();
    let (mut l, mut r) = (left.iter().peekable(), right.iter().peekable());
    let (mut only_left, mut only_right) = (None, None);
    loop {
        match (l.peek(), r.peek()) {
            (None, None) => break,
            (Some(a), Some(b)) => match a.cmp(b) {
                Ordering::Equal => {
                    l.next();
                    r.next();
                }
                Ordering::Less => {
                    let item = l.next();
                    only_left = only_left.or_else(|| item.cloned());
                }
                Ordering::Greater => {
                    let item = r.next();
                    only_right = only_right.or_else(|| item.cloned());
                }
            },
            (Some(_), None) => {
                let item = l.next();
                only_left = only_left.or_else(|| item.cloned());
            }
            (None, Some(_)) => {
                let item = r.next();
                only_right = only_right.or_else(|| item.cloned());
            }
        }
        if only_left.is_some() && only_right.is_some() {
            break;
        }
    }
    let shared = match (&only_left, &only_right) {
        (Some(item), None) => right.binary_search(item).is_ok(),
        (None, Some(item)) => left.binary_search(item).is_ok(),
        _ => false,
    };
    if only_left.is_none() && only_right.is_none() {
        return None;
    }
    Some(Difference { part, left: only_left, right: only_right, shared })
}

/// Which part of two policies' [`Terms`] differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Part {
    /// The dataset.
    Target,
    /// The ODRL profiles.
    Profile,
    /// The permissions.
    Permission,
    /// The prohibitions.
    Prohibition,
    /// The obligations.
    Obligation,
}

impl Part {
    /// The compact key: `target`, `profile`, `permission`, `prohibition`, `obligation`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Profile => "profile",
            Self::Permission => "permission",
            Self::Prohibition => "prohibition",
            Self::Obligation => "obligation",
        }
    }
}

/// Where two [`Terms`] differ: [`Terms::diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    part: Part,
    left: Option<String>,
    right: Option<String>,
    shared: bool,
}

impl Difference {
    /// The part that differs.
    pub fn part(&self) -> Part {
        self.part
    }

    /// The left side's item: its target, or the first profile or rule (as canonical JSON)
    /// it lists more often than the right; `None` when it lists nothing the right lacks.
    pub fn left(&self) -> Option<&str> {
        self.left.as_deref()
    }

    /// The right side's item, as [`Difference::left`].
    pub fn right(&self) -> Option<&str> {
        self.right.as_deref()
    }

    /// The difference in words, naming the two sides.
    pub(crate) fn between(&self, left: &str, right: &str) -> String {
        let part = self.part.as_str();
        match (&self.left, &self.right) {
            (Some(l), Some(r)) => format!("{part}: `{l}` on {left}, `{r}` on {right}"),
            (Some(item), None) | (None, Some(item)) => {
                let (more, less) = if self.left.is_some() { (left, right) } else { (right, left) };
                if self.shared {
                    format!("{part}: `{item}` listed more often on {more} than on {less}")
                } else {
                    format!("{part}: `{item}` only on {more}")
                }
            }
            (None, None) => format!("{part} differs"),
        }
    }
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.between("the left", "the right"))
    }
}

type Body = (Vec<String>, Vec<Rule>, Vec<Rule>, Vec<Rule>);

/// ODRL 2.2 properties outside the 2025-1 context that change what a policy grants. A JSON-LD
/// processor drops them; an ODRL engine on the other side may honour them.
const FOREIGN: [&str; 9] = [
    "inheritFrom",
    "conflict",
    "remedy",
    "consequence",
    "refinement",
    "unit",
    "dataType",
    "status",
    "rightOperandReference",
];

/// The first [`FOREIGN`] key at any depth below `v`, with its path relative to `v`.
fn foreign(v: &Value, path: &mut String) -> Option<(String, &'static str)> {
    match v {
        Value::Object(m) => m.iter().find_map(|(key, child)| {
            let len = path.len();
            path.push('/');
            path.push_str(key);
            let found = FOREIGN
                .iter()
                .find(|k| **k == key.as_str())
                .map(|k| (path.clone(), *k))
                .or_else(|| foreign(child, path));
            path.truncate(len);
            found
        }),
        Value::Array(items) => items.iter().enumerate().find_map(|(i, child)| {
            let len = path.len();
            path.push('/');
            path.push_str(&i.to_string());
            let found = foreign(child, path);
            path.truncate(len);
            found
        }),
        _ => None,
    }
}

fn body(f: &Fields<'_>) -> Result<Body, Refusal> {
    let whole: Map<String, Value> = f.entries().map(|(k, v)| (k.clone(), v.clone())).collect();
    if let Some((path, key)) = foreign(&Value::Object(whole), &mut String::new()) {
        return Err(f.refuse_at(
            path.trim_start_matches('/'),
            format_args!("`{key}` is an ODRL property outside the 2025-1 context that changes what a policy grants; it is not supported"),
        ));
    }
    let profile = match f.get("profile") {
        None => Vec::new(),
        Some(Value::String(s)) => alloc::vec![s.clone()],
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (i, item) in items.iter().enumerate() {
                match item {
                    Value::String(s) => out.push(s.clone()),
                    _ => return Err(f.refuse_at(&alloc::format!("profile/{i}"), "must be a string")),
                }
            }
            out
        }
        Some(_) => return Err(f.refuse("profile", "must be a string or an array of strings")),
    };
    let permission = rules(f, "permission")?;
    let prohibition = rules(f, "prohibition")?;
    let obligation = rules(f, "obligation")?;
    if permission.is_empty() && prohibition.is_empty() {
        return Err(f.refuse_here("needs a `permission` or a `prohibition`"));
    }
    Ok((profile, permission, prohibition, obligation))
}

fn rules(f: &Fields<'_>, key: &str) -> Result<Vec<Rule>, Refusal> {
    let Some(items) = f.array(key)? else {
        return Ok(Vec::new());
    };
    if items.is_empty() {
        return Err(f.refuse(key, "must not be empty when present"));
    }
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let rule = f.object_at(&alloc::format!("{key}/{i}"), item)?;
        out.push(Rule::from_json(&rule, key == "permission")?);
    }
    Ok(out)
}

fn write_body(
    m: &mut Map<String, Value>,
    profile: &[String],
    permission: &[Rule],
    prohibition: &[Rule],
    obligation: &[Rule],
) {
    match profile {
        [] => {}
        [one] => {
            m.insert("profile".into(), one.as_str().into());
        }
        many => {
            m.insert("profile".into(), Value::Array(many.iter().map(|p| p.as_str().into()).collect()));
        }
    }
    for (key, rules) in [("permission", permission), ("prohibition", prohibition), ("obligation", obligation)]
    {
        if !rules.is_empty() {
            m.insert(key.into(), Value::Array(rules.iter().map(Rule::to_json).collect()));
        }
    }
}

/// A permission, prohibition or duty: an action and the constraints on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// The action, for example `use`.
    pub action: String,
    /// All must hold for the rule to apply.
    pub constraint: Vec<Constraint>,
    /// What the assignee must do in return: a permission's duties. Empty on a prohibition or
    /// a duty.
    pub duty: Vec<Rule>,
}

impl Rule {
    /// A rule for `action` without constraints.
    pub fn new(action: impl Into<String>) -> Self {
        Self { action: action.into(), constraint: Vec::new(), duty: Vec::new() }
    }

    /// Adds a constraint.
    #[must_use]
    pub fn constrained(mut self, constraint: Constraint) -> Self {
        self.constraint.push(constraint);
        self
    }

    /// Adds a duty: what the assignee must do in return for this permission.
    #[must_use]
    pub fn with_duty(mut self, duty: Rule) -> Self {
        self.duty.push(duty);
        self
    }

    /// Compact JSON with sorted keys, the constraints and duties sorted (they all apply).
    fn canonical(&self) -> String {
        let mut out = format!(r#"{{"action":{}"#, Value::from(self.action.as_str()));
        if !self.constraint.is_empty() {
            out.push_str(r#","constraint":["#);
            out.push_str(&Constraint::canonical_set(&self.constraint));
            out.push(']');
        }
        if !self.duty.is_empty() {
            let mut duties: Vec<String> = self.duty.iter().map(Rule::canonical).collect();
            duties.sort_unstable();
            out.push_str(r#","duty":["#);
            out.push_str(&duties.join(","));
            out.push(']');
        }
        out.push('}');
        out
    }

    fn from_json(f: &Fields<'_>, permission: bool) -> Result<Self, Refusal> {
        if f.get("target").is_some() {
            return Err(f.refuse("target", "a rule must not have a target; the policy's target applies"));
        }
        for party in ["assignee", "assigner"] {
            if f.get(party).is_some() {
                return Err(f.refuse(party, "is not supported on a rule; the policy names its parties"));
            }
        }
        if !permission && f.get("duty").is_some() {
            return Err(f.refuse("duty", "only a permission has duties"));
        }
        let action = f.string("action")?.into();
        let constraint = constraints(f, "constraint")?;
        let duty = match f.array("duty")? {
            None => Vec::new(),
            Some(items) if items.is_empty() => return Err(f.refuse("duty", "must not be empty when present")),
            Some(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| Rule::from_json(&f.object_at(&format!("duty/{i}"), item)?, false))
                .collect::<Result<_, _>>()?,
        };
        Ok(Self { action, constraint, duty })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("action".into(), self.action.as_str().into());
        if !self.constraint.is_empty() {
            m.insert(
                "constraint".into(),
                Value::Array(self.constraint.iter().map(Constraint::to_json).collect()),
            );
        }
        if !self.duty.is_empty() {
            m.insert("duty".into(), Value::Array(self.duty.iter().map(Rule::to_json).collect()));
        }
        Value::Object(m)
    }
}

fn constraints(f: &Fields<'_>, key: &str) -> Result<Vec<Constraint>, Refusal> {
    let Some(items) = f.array(key)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let c = f.object_at(&alloc::format!("{key}/{i}"), item)?;
        out.push(Constraint::from_json(&c)?);
    }
    Ok(out)
}

type Combine = fn(Vec<Constraint>) -> Constraint;

/// A constraint: a comparison, or a logical combination of constraints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Constraint {
    /// `leftOperand operator rightOperand`.
    Atomic {
        /// What is compared, for example `purpose` or `dateTime`.
        left_operand: String,
        /// How.
        operator: Operator,
        /// With what.
        right_operand: RightOperand,
    },
    /// All hold.
    And(Vec<Constraint>),
    /// At least one holds.
    Or(Vec<Constraint>),
    /// Exactly one holds.
    Xone(Vec<Constraint>),
    /// All hold, evaluated in order.
    AndSequence(Vec<Constraint>),
}

impl Constraint {
    /// `left operator right`.
    pub fn atomic(left: impl Into<String>, operator: Operator, right: impl Into<RightOperand>) -> Self {
        Self::Atomic { left_operand: left.into(), operator, right_operand: right.into() }
    }

    /// Compact JSON with sorted keys; the operands of `and`, `or` and `xone` sorted,
    /// `andSequence` in order.
    fn canonical(&self) -> String {
        let (key, items) = match self {
            Self::Atomic { .. } => return self.to_json().to_string(),
            Self::And(items) => ("and", items),
            Self::Or(items) => ("or", items),
            Self::Xone(items) => ("xone", items),
            Self::AndSequence(items) => {
                let ordered: Vec<String> = items.iter().map(Self::canonical).collect();
                return format!(r#"{{"andSequence":[{}]}}"#, ordered.join(","));
            }
        };
        format!(r#"{{"{key}":[{}]}}"#, Self::canonical_set(items))
    }

    fn canonical_set(items: &[Self]) -> String {
        let mut set: Vec<String> = items.iter().map(Self::canonical).collect();
        set.sort_unstable();
        set.join(",")
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        let logical: [(&str, Combine); 4] = [
            ("and", Constraint::And),
            ("or", Constraint::Or),
            ("xone", Constraint::Xone),
            ("andSequence", Constraint::AndSequence),
        ];
        let mut found = None;
        for (key, make) in logical {
            if f.get(key).is_some() {
                if found.is_some() {
                    return Err(f.refuse(key, "a constraint has exactly one logical operator"));
                }
                found = Some((key, make));
            }
        }
        if let Some((key, make)) = found {
            return Ok(make(constraints(f, key)?));
        }
        let left_operand = f.string("leftOperand")?.into();
        let op = f.string("operator")?;
        let operator = Operator::parse(op).ok_or_else(|| f.refuse("operator", "not an ODRL operator"))?;
        let right = f.get("rightOperand").ok_or_else(|| f.refuse("rightOperand", "is missing"))?;
        let right_operand = RightOperand::from_json(f, "rightOperand", right, true)?;
        Ok(Self::Atomic { left_operand, operator, right_operand })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        let (key, items) = match self {
            Self::Atomic { left_operand, operator, right_operand } => {
                m.insert("leftOperand".into(), left_operand.as_str().into());
                m.insert("operator".into(), operator.as_str().into());
                m.insert("rightOperand".into(), right_operand.to_json());
                return Value::Object(m);
            }
            Self::And(items) => ("and", items),
            Self::Or(items) => ("or", items),
            Self::Xone(items) => ("xone", items),
            Self::AndSequence(items) => ("andSequence", items),
        };
        m.insert(key.into(), Value::Array(items.iter().map(Constraint::to_json).collect()));
        Value::Object(m)
    }
}

/// The 13 ODRL operators the 2025-1 schema admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operator {
    /// `eq`
    Eq,
    /// `gt`
    Gt,
    /// `gteq`
    Gteq,
    /// `lteq`
    Lteq,
    /// `hasPart`
    HasPart,
    /// `isA`
    IsA,
    /// `isAllOf`
    IsAllOf,
    /// `isAnyOf`
    IsAnyOf,
    /// `isNoneOf`
    IsNoneOf,
    /// `isPartOf`
    IsPartOf,
    /// `lt`
    Lt,
    /// `term-lteq`
    TermLteq,
    /// `neq`
    Neq,
}

impl Operator {
    const ALL: [Self; 13] = [
        Self::Eq,
        Self::Gt,
        Self::Gteq,
        Self::Lteq,
        Self::HasPart,
        Self::IsA,
        Self::IsAllOf,
        Self::IsAnyOf,
        Self::IsNoneOf,
        Self::IsPartOf,
        Self::Lt,
        Self::TermLteq,
        Self::Neq,
    ];

    /// The compact term.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eq => "eq",
            Self::Gt => "gt",
            Self::Gteq => "gteq",
            Self::Lteq => "lteq",
            Self::HasPart => "hasPart",
            Self::IsA => "isA",
            Self::IsAllOf => "isAllOf",
            Self::IsAnyOf => "isAnyOf",
            Self::IsNoneOf => "isNoneOf",
            Self::IsPartOf => "isPartOf",
            Self::Lt => "lt",
            Self::TermLteq => "term-lteq",
            Self::Neq => "neq",
        }
    }

    /// The operator with this compact term.
    pub fn parse(term: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.as_str() == term)
    }
}

/// The value a constraint compares with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RightOperand {
    /// A plain string.
    Literal(String),
    /// `{"@id": …}`: a reference to a resource.
    Reference(String),
    /// `{"@value": …, "@type": …}`: a typed literal.
    Typed {
        /// The lexical value.
        value: String,
        /// The datatype IRI or term, for example `xsd:dateTime`.
        datatype: String,
    },
    /// Several values.
    List(Vec<RightOperand>),
}

impl From<&str> for RightOperand {
    fn from(s: &str) -> Self {
        Self::Literal(s.into())
    }
}

impl From<String> for RightOperand {
    fn from(s: String) -> Self {
        Self::Literal(s)
    }
}

impl RightOperand {
    fn from_json(f: &Fields<'_>, key: &str, v: &Value, list_ok: bool) -> Result<Self, Refusal> {
        match v {
            Value::String(s) => Ok(Self::Literal(s.clone())),
            Value::Array(items) if list_ok => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    out.push(Self::from_json(f, &alloc::format!("{key}/{i}"), item, false)?);
                }
                Ok(Self::List(out))
            }
            Value::Object(m) => {
                let text = |k: &str| match m.get(k) {
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => None,
                };
                match (text("@id"), text("@value"), text("@type")) {
                    (Some(id), None, None) => Ok(Self::Reference(id)),
                    (None, Some(value), Some(datatype)) => Ok(Self::Typed { value, datatype }),
                    _ => Err(f.refuse(
                        key,
                        "an object operand is {\"@id\"} or {\"@value\", \"@type\"}, with string values",
                    )),
                }
            }
            _ => Err(f.refuse(key, "must be a string, an object or an array")),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::Literal(s) => s.as_str().into(),
            Self::Reference(id) => {
                let mut m = Map::new();
                m.insert("@id".into(), id.as_str().into());
                Value::Object(m)
            }
            Self::Typed { value, datatype } => {
                let mut m = Map::new();
                m.insert("@value".into(), value.as_str().into());
                m.insert("@type".into(), datatype.as_str().into());
                Value::Object(m)
            }
            Self::List(items) => Value::Array(items.iter().map(Self::to_json).collect()),
        }
    }
}
