//! Three-valued evaluation: permit, deny or unknown, every verdict explained, and nothing the
//! evaluator cannot decide ever permits.

use dataspace::Timestamp;
use dataspace::policy::{Constraint, Facts, MessageOffer, Operator, RightOperand, Rule, Verdict};

const ALL_OPERATORS: [Operator; 13] = [
    Operator::Eq,
    Operator::Neq,
    Operator::Lt,
    Operator::Lteq,
    Operator::Gt,
    Operator::Gteq,
    Operator::IsA,
    Operator::HasPart,
    Operator::IsPartOf,
    Operator::IsAllOf,
    Operator::IsAnyOf,
    Operator::IsNoneOf,
    Operator::TermLteq,
];

fn policy() -> MessageOffer {
    MessageOffer::new("urn:offer:1".parse().unwrap(), "urn:dataset:1".parse().unwrap())
}

fn now() -> Timestamp {
    "2026-06-01T12:00:00Z".parse().unwrap()
}

fn eval(p: &MessageOffer, facts: &Facts) -> Verdict {
    p.terms().evaluate("use", facts)
}

fn purpose(value: &str) -> Constraint {
    Constraint::atomic("purpose", Operator::Eq, value)
}

#[test]
fn a_purpose_constraint_permits_denies_or_is_unknown() {
    let p = policy().permit(Rule::new("use").constrained(purpose("research")));
    assert_eq!(eval(&p, &Facts::at(now()).with("purpose", "research")), Verdict::Permit { duties: vec![] });

    let Verdict::Deny(why) = eval(&p, &Facts::at(now()).with("purpose", "marketing")) else { panic!() };
    assert_eq!(why.path(), "/permission/0/constraint/0");
    assert!(why.detail().contains("purpose eq") && why.detail().contains("marketing"), "{why}");

    let Verdict::Unknown(why) = eval(&p, &Facts::at(now())) else { panic!() };
    assert_eq!(why.path(), "/permission/0/constraint/0");
    assert!(why.detail().contains("no fact for `purpose`"), "{why}");
}

#[test]
fn odrl_names_are_one_name() {
    let p = policy().permit(Rule::new("odrl:use").constrained(Constraint::atomic(
        "http://www.w3.org/ns/odrl/2/purpose",
        Operator::Eq,
        "research",
    )));
    assert!(eval(&p, &Facts::at(now()).with("odrl:purpose", "research")).is_permit());
    assert!(
        p.terms()
            .evaluate("http://www.w3.org/ns/odrl/2/use", &Facts::at(now()).with("purpose", "research"))
            .is_permit()
    );
}

#[test]
fn a_prohibition_that_holds_denies_even_beside_a_permission() {
    let p = policy().permit(Rule::new("use")).prohibit(Rule::new("use").constrained(purpose("marketing")));
    assert!(eval(&p, &Facts::at(now()).with("purpose", "research")).is_permit());
    let Verdict::Deny(why) = eval(&p, &Facts::at(now()).with("purpose", "marketing")) else { panic!() };
    assert_eq!(why.path(), "/prohibition/0");
    // A prohibition that might hold keeps the permission from permitting.
    assert!(matches!(eval(&p, &Facts::at(now())), Verdict::Unknown(_)));
}

#[test]
fn a_prohibition_of_use_covers_every_action_a_permission_of_use_only_use() {
    let p = policy().permit(Rule::new("use")).prohibit(Rule::new("distribute"));
    assert!(eval(&p, &Facts::at(now())).is_permit(), "a distribute prohibition does not touch use");
    let Verdict::Deny(why) = p.terms().evaluate("distribute", &Facts::at(now())) else { panic!() };
    assert_eq!(why.path(), "/prohibition/0");
    let Verdict::Deny(why) = p.terms().evaluate("read", &Facts::at(now())) else { panic!() };
    assert!(why.detail().contains("no permission is for `read`"), "{why}");

    let everything = policy().permit(Rule::new("read")).prohibit(Rule::new("use"));
    assert!(!everything.terms().evaluate("read", &Facts::at(now())).is_permit());
}

#[test]
fn ontology_operators_are_unknown() {
    for op in [Operator::IsA, Operator::HasPart, Operator::IsPartOf, Operator::TermLteq] {
        let p = policy().permit(Rule::new("use").constrained(Constraint::atomic("purpose", op, "research")));
        let Verdict::Unknown(why) = eval(&p, &Facts::at(now()).with("purpose", "research")) else {
            panic!("{op:?}")
        };
        assert!(why.detail().contains("ontology"), "{why}");
    }
}

#[test]
fn a_permit_carries_its_duties_and_the_obligations() {
    let p = policy()
        .permit(Rule::new("use").with_duty(Rule::new("delete")))
        .permit(Rule::new("use").constrained(purpose("never")).with_duty(Rule::new("pay")))
        .oblige(Rule::new("attribute"));
    let Verdict::Permit { duties } = eval(&p, &Facts::at(now()).with("purpose", "research")) else {
        panic!()
    };
    let actions: Vec<_> = duties.iter().map(|d| d.action.as_str()).collect();
    assert_eq!(actions, ["delete", "attribute"], "only the duties of the permission that granted");
}

#[test]
fn a_time_window_holds_inside_and_not_outside() {
    let until = |op, at: &str| {
        Constraint::atomic(
            "dateTime",
            op,
            RightOperand::Typed { value: at.into(), datatype: "xsd:dateTime".into() },
        )
    };
    let p = policy().permit(
        Rule::new("use")
            .constrained(until(Operator::Gteq, "2026-01-01T00:00:00Z"))
            .constrained(until(Operator::Lt, "2027-01-01T00:00:00+01:00")),
    );
    assert!(eval(&p, &Facts::at(now())).is_permit());
    let late = "2026-12-31T23:30:00Z".parse().unwrap();
    assert!(matches!(eval(&p, &Facts::at(late)), Verdict::Deny(_)), "the offset counts");
    let early = "2025-12-31T23:59:59Z".parse().unwrap();
    assert!(matches!(eval(&p, &Facts::at(early)), Verdict::Deny(_)));
    // A plain literal compares as a time against the clock too.
    let plain = policy().permit(Rule::new("use").constrained(Constraint::atomic(
        "dateTime",
        Operator::Lt,
        "2026-01-01T00:00:00Z",
    )));
    assert!(matches!(eval(&plain, &Facts::at(now())), Verdict::Deny(_)));
}

#[test]
fn numbers_compare_as_numbers_and_nothing_else_orders() {
    let count = |op, right: RightOperand| {
        policy().permit(Rule::new("use").constrained(Constraint::atomic("count", op, right)))
    };
    assert!(
        eval(&count(Operator::Lt, "10".into()), &Facts::at(now()).with("count", "9")).is_permit(),
        "not text order"
    );
    let typed = RightOperand::Typed {
        value: "1e2".into(),
        datatype: "http://www.w3.org/2001/XMLSchema#integer".into(),
    };
    assert!(eval(&count(Operator::Lteq, typed), &Facts::at(now()).with("count", "100.0")).is_permit());
    for (fact, right) in [("NaN", "1"), ("inf", "1"), ("1", "infinity"), ("abc", "def"), ("1", "x")] {
        assert!(
            matches!(
                eval(&count(Operator::Gt, right.into()), &Facts::at(now()).with("count", fact)),
                Verdict::Unknown(_)
            ),
            "{fact} > {right}"
        );
    }
    let odd = RightOperand::Typed { value: "P30D".into(), datatype: "xsd:duration".into() };
    let Verdict::Unknown(why) = eval(&count(Operator::Lt, odd), &Facts::at(now()).with("count", "1")) else {
        panic!()
    };
    assert!(why.detail().contains("xsd:duration"), "{why}");
}

#[test]
fn set_operators_compare_sets() {
    let list = || RightOperand::List(vec!["gold".into(), "silver".into()]);
    let p = |op| policy().permit(Rule::new("use").constrained(Constraint::atomic("membership", op, list())));
    let gold = Facts::at(now()).with_set("membership", ["gold", "eu"]);
    let both = Facts::at(now()).with_set("membership", ["silver", "gold"]);
    let none = Facts::at(now()).with("membership", "bronze");
    assert!(eval(&p(Operator::IsAnyOf), &gold).is_permit());
    assert!(!eval(&p(Operator::IsAnyOf), &none).is_permit());
    assert!(eval(&p(Operator::IsNoneOf), &none).is_permit());
    assert!(!eval(&p(Operator::IsNoneOf), &gold).is_permit());
    assert!(eval(&p(Operator::IsAllOf), &both).is_permit());
    assert!(!eval(&p(Operator::IsAllOf), &gold).is_permit());
    // A set does not `eq` anything: ambiguous, so unknown.
    let eq =
        policy().permit(Rule::new("use").constrained(Constraint::atomic("membership", Operator::Eq, "gold")));
    assert!(matches!(eval(&eq, &gold), Verdict::Unknown(_)));
}

#[test]
fn logical_constraints_over_three_values() {
    let yes = || purpose("research");
    let no = || purpose("marketing");
    let unknown = || Constraint::atomic("region", Operator::Eq, "EU");
    let facts = Facts::at(now()).with("purpose", "research");
    let check = |c: Constraint| eval(&policy().permit(Rule::new("use").constrained(c)), &facts);
    let kind = |v: &Verdict| match v {
        Verdict::Permit { .. } => "permit",
        Verdict::Deny(_) => "deny",
        Verdict::Unknown(_) => "unknown",
    };
    for (c, expected) in [
        (Constraint::And(vec![yes(), unknown()]), "unknown"),
        (Constraint::And(vec![unknown(), no()]), "deny"),
        (Constraint::Or(vec![unknown(), yes()]), "permit"),
        (Constraint::Or(vec![unknown(), no()]), "unknown"),
        (Constraint::Or(vec![no(), no()]), "deny"),
        (Constraint::Xone(vec![yes(), unknown()]), "unknown"),
        (Constraint::Xone(vec![yes(), yes(), unknown()]), "deny"),
        (Constraint::Xone(vec![yes(), no()]), "permit"),
        (Constraint::Xone(vec![no(), no()]), "deny"),
        (Constraint::AndSequence(vec![no(), unknown()]), "deny"),
        (Constraint::AndSequence(vec![unknown(), no()]), "unknown"),
        (Constraint::AndSequence(vec![yes(), yes()]), "permit"),
    ] {
        let v = check(c.clone());
        assert_eq!(kind(&v), expected, "{c:?}: {v}");
    }
}

#[test]
fn a_missing_fact_never_permits_whatever_the_operator_or_form() {
    let rights = [
        RightOperand::Literal("1".into()),
        RightOperand::Reference("urn:x".into()),
        RightOperand::Typed { value: "1".into(), datatype: "xsd:integer".into() },
        RightOperand::Typed { value: "2026-01-01T00:00:00Z".into(), datatype: "xsd:dateTime".into() },
        RightOperand::List(vec!["1".into(), "2".into()]),
    ];
    let yes = || Constraint::atomic("purpose", Operator::Eq, "research");
    let no = || Constraint::atomic("purpose", Operator::Eq, "marketing");
    // Each form puts the undecidable constraint `c` beside true (`y`) and false (`n`) operands.
    let forms: [fn(Constraint, Constraint, Constraint) -> Constraint; 7] = [
        |c, _, _| c,
        |c, y, _| Constraint::And(vec![y, c]),
        |c, _, n| Constraint::Or(vec![c, n]),
        |c, _, n| Constraint::Xone(vec![c, n]),
        |c, y, _| Constraint::AndSequence(vec![y, c]),
        |c, y, _| Constraint::Or(vec![Constraint::And(vec![c, y])]),
        |c, y, n| Constraint::Xone(vec![Constraint::Or(vec![c]), Constraint::And(vec![y, n])]),
    ];
    let facts = Facts::at(now()).with("purpose", "research");
    let mut checked = 0;
    for op in ALL_OPERATORS {
        for right in &rights {
            for form in forms {
                let missing = Constraint::atomic("absent", op, right.clone());
                for p in [
                    policy().permit(Rule::new("use").constrained(form(missing.clone(), yes(), no()))),
                    policy().permit(Rule::new("use")).prohibit(Rule::new("use").constrained(form(
                        missing.clone(),
                        yes(),
                        no(),
                    ))),
                ] {
                    let v = eval(&p, &facts);
                    assert!(!v.is_permit(), "{op:?} {right:?}: {v}");
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 13 * 5 * 7 * 2);
}

#[test]
fn an_undeclared_profile_makes_the_policy_unknown() {
    let mut p = policy().permit(Rule::new("use"));
    p.profile.push("https://example.org/profile/v1".into());
    let Verdict::Unknown(why) = eval(&p, &Facts::at(now())) else { panic!() };
    assert_eq!(why.path(), "/profile");
    assert!(why.detail().contains("https://example.org/profile/v1"), "{why}");
    assert!(eval(&p, &Facts::at(now()).understanding("https://example.org/profile/v1")).is_permit());
}

#[test]
fn verdicts_read_as_sentences() {
    let p = policy().permit(Rule::new("use").constrained(purpose("research")).with_duty(Rule::new("delete")));
    assert_eq!(
        eval(&p, &Facts::at(now()).with("purpose", "research")).to_string(),
        "permit, with the duties delete"
    );
    assert_eq!(
        eval(&p, &Facts::at(now())).to_string(),
        "unknown at /permission/0/constraint/0: `purpose eq …`: no fact for `purpose`"
    );
}
