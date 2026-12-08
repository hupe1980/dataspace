//! Three-valued evaluation: permit, deny or unknown, and unknown is never permit.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

use super::{Constraint, Operator, RightOperand, Rule, Terms};
use crate::time::Timestamp;

const ODRL: &str = "http://www.w3.org/ns/odrl/2/";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

/// The local name of an ODRL term: `use`, `odrl:use` and the ODRL IRI are one term.
fn term(raw: &str) -> &str {
    raw.strip_prefix(ODRL).or_else(|| raw.strip_prefix("odrl:")).unwrap_or(raw)
}

/// What the caller knows when it asks whether a policy permits an action: the time, values of
/// left operands such as `purpose`, and the ODRL profiles it understands.
///
/// Keys are left operands: `purpose`, `odrl:purpose` and the ODRL IRI name one fact.
///
/// ```
/// use dataspace::policy::Facts;
/// use dataspace::Timestamp;
/// let facts = Facts::at(Timestamp::from_unix_millis(0))
///     .with("purpose", "research")
///     .with_set("membership", ["gold", "eu"])
///     .understanding("https://example.org/profile/v1");
/// # let _ = facts;
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    now: Timestamp,
    values: BTreeMap<String, Fact>,
    profiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fact {
    One(String),
    Set(Vec<String>),
}

impl Facts {
    /// Facts at `now`: the `dateTime` left operand.
    pub fn at(now: Timestamp) -> Self {
        Self { now, values: BTreeMap::new(), profiles: Vec::new() }
    }

    /// The left operand `operand` has the value `value`.
    #[must_use]
    pub fn with(mut self, operand: &str, value: impl Into<String>) -> Self {
        self.values.insert(term(operand).into(), Fact::One(value.into()));
        self
    }

    /// The left operand `operand` has every value of `values`, for example memberships.
    #[must_use]
    pub fn with_set<I>(mut self, operand: &str, values: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        self.values.insert(term(operand).into(), Fact::Set(values.into_iter().map(Into::into).collect()));
        self
    }

    /// The caller understands the ODRL profile `profile`. A policy that conforms to a profile
    /// the caller does not understand is unknown as a whole `[ODRL-IM §3.2]`.
    #[must_use]
    pub fn understanding(mut self, profile: impl Into<String>) -> Self {
        self.profiles.push(profile.into());
        self
    }

    fn get(&self, operand: &str) -> Option<Value<'_>> {
        let name = term(operand);
        match self.values.get(name) {
            Some(Fact::One(v)) => Some(Value::One(v)),
            Some(Fact::Set(v)) => Some(Value::Set(v)),
            None if name == "dateTime" => Some(Value::Now(self.now)),
            None => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Value<'a> {
    One(&'a str),
    Set(&'a [String]),
    Now(Timestamp),
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::One(v) => write!(f, "`{v}`"),
            Self::Set(v) => write!(f, "{v:?}"),
            Self::Now(t) => write!(f, "`{t}`"),
        }
    }
}

/// Whether a policy permits an action: [`Terms::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Verdict {
    /// A permission holds and no prohibition does or might.
    Permit {
        /// What comes with the permit: the duties of the permissions that granted it and the
        /// policy's obligations. Whether they will be fulfilled is the caller's to track.
        duties: Vec<Rule>,
    },
    /// A prohibition holds, or no permission does.
    Deny(Explanation),
    /// The policy cannot be decided from the facts: a missing fact, an operator that needs an
    /// ontology, an undeclared profile. Never a permit.
    Unknown(Explanation),
}

impl Verdict {
    /// Whether this is [`Verdict::Permit`].
    pub fn is_permit(&self) -> bool {
        matches!(self, Self::Permit { .. })
    }
}

/// Why a policy was denied or unknown: where in the policy, and what was decided there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    path: String,
    detail: String,
}

impl Explanation {
    fn new(path: &str, detail: impl Into<String>) -> Self {
        Self { path: if path.is_empty() { "/".into() } else { path.into() }, detail: detail.into() }
    }

    /// A JSON pointer within the policy, for example `/permission/0/constraint/1`.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// What was decided there, naming the operand, the operator and the fact.
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for Explanation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at {}: {}", self.path, self.detail)
    }
}

/// The value of a constraint or rule.
enum Tri {
    True,
    False(Explanation),
    Unknown(Explanation),
}

impl Terms<'_> {
    /// Whether these terms permit `action` for `facts`.
    ///
    /// A rule applies when its action is `action` (`use`, `odrl:use` and the ODRL IRI are one
    /// action); a prohibition of `use` applies to every action. A prohibition that holds
    /// denies, even when a permission holds — ODRL's default conflict strategy, `invalid`
    /// `[ODRL-IM §2.10]`. Anything that cannot be decided is unknown, and unknown is never a
    /// permit.
    ///
    /// ```
    /// use dataspace::policy::{Constraint, Facts, MessageOffer, Operator, Rule, Verdict};
    /// use dataspace::Timestamp;
    /// let offer = MessageOffer::new("urn:offer:1".parse()?, "urn:dataset:1".parse()?)
    ///     .permit(Rule::new("use").constrained(Constraint::atomic("purpose", Operator::Eq, "research")));
    /// let facts = Facts::at(Timestamp::from_unix_millis(0)).with("purpose", "research");
    /// assert!(offer.terms().evaluate("use", &facts).is_permit());
    /// assert!(matches!(offer.terms().evaluate("use", &Facts::at(Timestamp::from_unix_millis(0))), Verdict::Unknown(_)));
    /// # Ok::<(), dataspace::id::IdError>(())
    /// ```
    pub fn evaluate(&self, action: &str, facts: &Facts) -> Verdict {
        let action = term(action);
        for (i, profile) in self.profile.iter().enumerate() {
            if !facts.profiles.iter().any(|p| p == profile) {
                let path = if self.profile.len() == 1 { "/profile".into() } else { format!("/profile/{i}") };
                return Verdict::Unknown(Explanation::new(
                    &path,
                    format!(
                        "the policy conforms to the profile `{profile}`, which is not declared as understood"
                    ),
                ));
            }
        }

        let mut prohibition_unknown = None;
        for (i, rule) in self.prohibition.iter().enumerate() {
            if term(&rule.action) != action && term(&rule.action) != "use" {
                continue;
            }
            let path = format!("/prohibition/{i}");
            match rule_holds(rule, &path, facts) {
                Tri::True => {
                    return Verdict::Deny(Explanation::new(
                        &path,
                        format!("the prohibition of `{}` holds", rule.action),
                    ));
                }
                Tri::Unknown(why) => {
                    prohibition_unknown = prohibition_unknown.or(Some(why));
                }
                Tri::False(_) => {}
            }
        }

        let (mut granted, mut first_false, mut first_unknown) = (Vec::new(), None, None);
        for (i, rule) in self.permission.iter().enumerate() {
            if term(&rule.action) != action {
                continue;
            }
            match rule_holds(rule, &format!("/permission/{i}"), facts) {
                Tri::True => granted.push(rule),
                Tri::False(why) => first_false = first_false.or(Some(why)),
                Tri::Unknown(why) => first_unknown = first_unknown.or(Some(why)),
            }
        }

        if granted.is_empty() {
            return match (first_unknown, first_false) {
                (Some(why), _) => Verdict::Unknown(why),
                (None, Some(why)) => Verdict::Deny(why),
                (None, None) => {
                    Verdict::Deny(Explanation::new("/permission", format!("no permission is for `{action}`")))
                }
            };
        }
        if let Some(why) = prohibition_unknown {
            return Verdict::Unknown(why);
        }
        let duties = granted.iter().flat_map(|r| r.duty.iter()).chain(self.obligation).cloned().collect();
        Verdict::Permit { duties }
    }
}

/// A rule holds when all its constraints do.
fn rule_holds(rule: &Rule, path: &str, facts: &Facts) -> Tri {
    all(rule
        .constraint
        .iter()
        .enumerate()
        .map(|(i, c)| constraint(c, &format!("{path}/constraint/{i}"), facts)))
}

/// `and`: false on the first false; otherwise unknown on any unknown.
fn all(items: impl Iterator<Item = Tri>) -> Tri {
    let mut unknown = None;
    for t in items {
        match t {
            Tri::True => {}
            Tri::False(why) => return Tri::False(why),
            Tri::Unknown(why) => unknown = unknown.or(Some(why)),
        }
    }
    unknown.map_or(Tri::True, Tri::Unknown)
}

fn constraint(c: &Constraint, path: &str, facts: &Facts) -> Tri {
    let operands = |key: &str, items: &[Constraint]| -> Vec<Tri> {
        items.iter().enumerate().map(|(i, c)| constraint(c, &format!("{path}/{key}/{i}"), facts)).collect()
    };
    match c {
        Constraint::Atomic { left_operand, operator, right_operand } => {
            atomic(left_operand, *operator, right_operand, path, facts)
        }
        Constraint::And(items) => all(operands("and", items).into_iter()),
        Constraint::AndSequence(items) => {
            for t in operands("andSequence", items) {
                match t {
                    Tri::True => {}
                    other => return other,
                }
            }
            Tri::True
        }
        Constraint::Or(items) => {
            let mut unknown = None;
            for t in operands("or", items) {
                match t {
                    Tri::True => return Tri::True,
                    Tri::Unknown(why) => unknown = unknown.or(Some(why)),
                    Tri::False(_) => {}
                }
            }
            unknown
                .map_or_else(|| Tri::False(Explanation::new(path, "no operand of `or` holds")), Tri::Unknown)
        }
        Constraint::Xone(items) => {
            let (mut trues, mut unknown) = (0_usize, None);
            for t in operands("xone", items) {
                match t {
                    Tri::True => trues += 1,
                    Tri::Unknown(why) => unknown = unknown.or(Some(why)),
                    Tri::False(_) => {}
                }
            }
            match (trues, unknown) {
                (n, _) if n > 1 => {
                    Tri::False(Explanation::new(path, "more than one operand of `xone` holds"))
                }
                (_, Some(why)) => Tri::Unknown(why),
                (1, None) => Tri::True,
                _ => Tri::False(Explanation::new(path, "no operand of `xone` holds")),
            }
        }
    }
}

/// How two values compare.
#[derive(Clone, Copy)]
enum Kind {
    Text,
    Number,
    Time,
}

fn kind_of_datatype(datatype: &str) -> Option<Kind> {
    let local = datatype.strip_prefix(XSD).or_else(|| datatype.strip_prefix("xsd:"))?;
    Some(match local {
        "string" | "anyURI" | "token" => Kind::Text,
        "dateTime" | "dateTimeStamp" => Kind::Time,
        "integer" | "decimal" | "double" | "float" | "int" | "long" | "short" | "byte"
        | "nonNegativeInteger" | "positiveInteger" | "negativeInteger" | "nonPositiveInteger"
        | "unsignedInt" | "unsignedLong" | "unsignedShort" | "unsignedByte" => Kind::Number,
        _ => return None,
    })
}

/// A decimal number in the strict grammar `-?digits(.digits)?([eE][+-]?digits)?`: never `NaN`
/// or `inf`.
fn number(raw: &str) -> Option<f64> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let body = raw.strip_prefix('-').unwrap_or(raw);
    let (mantissa, exponent) = match body.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e.strip_prefix(['+', '-']).unwrap_or(e))),
        None => (body, None),
    };
    let ok_mantissa = match mantissa.split_once('.') {
        Some((i, f)) => digits(i) && digits(f),
        None => digits(mantissa),
    };
    if !ok_mantissa || exponent.is_some_and(|e| !digits(e)) {
        return None;
    }
    raw.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn atomic(left: &str, op: Operator, right: &RightOperand, path: &str, facts: &Facts) -> Tri {
    let shown = format!("`{left} {} …`", op.as_str());
    let unknown = |detail: String| Tri::Unknown(Explanation::new(path, detail));
    if matches!(op, Operator::IsA | Operator::HasPart | Operator::IsPartOf | Operator::TermLteq) {
        return unknown(format!(
            "{shown}: `{}` needs an ontology, which the crate does not have",
            op.as_str()
        ));
    }
    let Some(fact) = facts.get(left) else {
        return unknown(format!("{shown}: no fact for `{left}`"));
    };
    let verdict = |holds: bool| {
        if holds {
            Tri::True
        } else {
            Tri::False(Explanation::new(path, format!("{shown} does not hold for {fact}")))
        }
    };

    if matches!(op, Operator::IsAnyOf | Operator::IsNoneOf | Operator::IsAllOf) {
        let Some(list) = texts(right) else {
            return unknown(format!("{shown}: the right operand is not a list of values"));
        };
        let have: Vec<&str> = match fact {
            Value::One(v) => alloc::vec![v],
            Value::Set(v) => v.iter().map(String::as_str).collect(),
            Value::Now(_) => return unknown(format!("{shown}: a time is not a set")),
        };
        return verdict(match op {
            Operator::IsAnyOf => have.iter().any(|h| list.contains(h)),
            Operator::IsNoneOf => !have.iter().any(|h| list.contains(h)),
            _ => list.iter().all(|l| have.contains(l)),
        });
    }

    let (raw, kind) = match right {
        RightOperand::Literal(v) | RightOperand::Reference(v) => (v.as_str(), None),
        RightOperand::Typed { value, datatype } => match kind_of_datatype(datatype) {
            Some(k) => (value.as_str(), Some(k)),
            None => return unknown(format!("{shown}: the datatype `{datatype}` is not supported")),
        },
        RightOperand::List(_) => {
            return unknown(format!("{shown}: `{}` does not compare with a list", op.as_str()));
        }
    };
    let ordering = !matches!(op, Operator::Eq | Operator::Neq);
    let kind = match (kind, fact) {
        (Some(k), _) => k,
        (None, Value::Now(_)) => Kind::Time,
        (None, Value::One(v)) if ordering && number(v).is_some() && number(raw).is_some() => Kind::Number,
        (None, _) if ordering => {
            return unknown(format!("{shown}: `{raw}` is neither a number nor a typed literal to order by"));
        }
        (None, _) => Kind::Text,
    };
    let fact_text = match fact {
        Value::One(v) => Some(v),
        Value::Set(_) => return unknown(format!("{shown}: `{left}` is a set; use `isAnyOf` or `isAllOf`")),
        Value::Now(_) => None,
    };
    let cmp = match kind {
        Kind::Text => fact_text.map(|v| v.cmp(raw)),
        Kind::Number => fact_text.and_then(number).zip(number(raw)).and_then(|(a, b)| a.partial_cmp(&b)),
        Kind::Time => {
            let a = match fact {
                Value::Now(t) => Some(t),
                _ => fact_text.and_then(|v| v.parse::<Timestamp>().ok()),
            };
            a.zip(raw.parse::<Timestamp>().ok()).map(|(a, b)| a.cmp(&b))
        }
    };
    let Some(cmp) = cmp else {
        return unknown(format!("{shown}: {fact} and `{raw}` do not compare"));
    };
    verdict(match op {
        Operator::Eq => cmp == Ordering::Equal,
        Operator::Neq => cmp != Ordering::Equal,
        Operator::Lt => cmp == Ordering::Less,
        Operator::Lteq => cmp != Ordering::Greater,
        Operator::Gt => cmp == Ordering::Greater,
        _ => cmp != Ordering::Less,
    })
}

/// The values of a list operand, or the one value of a single operand.
fn texts(right: &RightOperand) -> Option<Vec<&str>> {
    fn one(r: &RightOperand) -> Option<&str> {
        match r {
            RightOperand::Literal(v) | RightOperand::Reference(v) | RightOperand::Typed { value: v, .. } => {
                Some(v)
            }
            RightOperand::List(_) => None,
        }
    }
    match right {
        RightOperand::List(items) => items.iter().map(one).collect(),
        other => one(other).map(|v| alloc::vec![v]),
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permit { duties } if duties.is_empty() => f.write_str("permit"),
            Self::Permit { duties } => {
                let actions: Vec<&str> = duties.iter().map(|d| d.action.as_str()).collect();
                write!(f, "permit, with the duties {}", actions.join(", "))
            }
            Self::Deny(why) => write!(f, "deny {why}"),
            Self::Unknown(why) => write!(f, "unknown {why}"),
        }
    }
}
