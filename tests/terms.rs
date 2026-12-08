//! Terms are compared by meaning: order is free where ODRL says so, nowhere else.

use dataspace::policy::{Constraint, MessageOffer, Operator, Part, Rule};

fn offer() -> MessageOffer {
    MessageOffer::new("urn:offer:1".parse().unwrap(), "urn:dataset:1".parse().unwrap())
}

fn atom(left: &str, right: &str) -> Constraint {
    Constraint::atomic(left, Operator::Eq, right)
}

#[test]
fn the_order_of_rules_and_constraints_does_not_count() {
    let a = offer()
        .permit(Rule::new("use").constrained(atom("purpose", "research")).constrained(atom("spatial", "EU")))
        .permit(Rule::new("read").constrained(Constraint::And(vec![atom("a", "1"), atom("b", "2")])))
        .permit(Rule::new("print").constrained(Constraint::Or(vec![atom("a", "1"), atom("b", "2")])))
        .prohibit(Rule::new("sell").constrained(Constraint::Xone(vec![atom("a", "1"), atom("b", "2")])));
    let b = offer()
        .permit(Rule::new("print").constrained(Constraint::Or(vec![atom("b", "2"), atom("a", "1")])))
        .permit(Rule::new("read").constrained(Constraint::And(vec![atom("b", "2"), atom("a", "1")])))
        .permit(Rule::new("use").constrained(atom("spatial", "EU")).constrained(atom("purpose", "research")))
        .prohibit(Rule::new("sell").constrained(Constraint::Xone(vec![atom("b", "2"), atom("a", "1")])));
    assert_ne!(a, b, "== compares as written");
    assert_eq!(a.terms(), b.terms());
    assert_eq!(a.terms().diff(&b.terms()), None);
}

#[test]
fn the_order_inside_and_sequence_counts() {
    let a = offer()
        .permit(Rule::new("use").constrained(Constraint::AndSequence(vec![atom("a", "1"), atom("b", "2")])));
    let b = offer()
        .permit(Rule::new("use").constrained(Constraint::AndSequence(vec![atom("b", "2"), atom("a", "1")])));
    let d = a.terms().diff(&b.terms()).expect("andSequence is ordered");
    assert_eq!(d.part(), Part::Permission);
}

#[test]
fn a_rule_listed_twice_is_not_the_same_as_once() {
    let once = offer().permit(Rule::new("use"));
    let twice = offer().permit(Rule::new("use")).permit(Rule::new("use"));
    let d = twice.terms().diff(&once.terms()).expect("repetition counts");
    assert_eq!((d.part(), d.left(), d.right()), (Part::Permission, Some(r#"{"action":"use"}"#), None));
    assert_eq!(
        d.to_string(),
        r#"permission: `{"action":"use"}` listed more often on the left than on the right"#
    );
}

#[test]
fn profiles_compare_as_a_set_of_values() {
    let mut a = offer().permit(Rule::new("use"));
    a.profile = vec!["https://p.example/1".into(), "https://p.example/2".into()];
    let mut b = a.clone();
    b.profile.reverse();
    assert_eq!(a.terms(), b.terms());
    b.profile.pop();
    let d = a.terms().diff(&b.terms()).expect("a profile less");
    assert_eq!((d.part(), d.left()), (Part::Profile, Some("https://p.example/1")));
}

#[test]
fn the_first_difference_names_part_and_item() {
    let a = offer().permit(Rule::new("use").constrained(atom("purpose", "research")));
    let b = offer().permit(Rule::new("use").constrained(atom("purpose", "marketing")));
    let d = a.terms().diff(&b.terms()).unwrap();
    let rule = |value: &str| {
        format!(
            r#"{{"action":"use","constraint":[{{"leftOperand":"purpose","operator":"eq","rightOperand":"{value}"}}]}}"#
        )
    };
    assert_eq!(d.part(), Part::Permission);
    assert_eq!((d.left(), d.right()), (Some(rule("research").as_str()), Some(rule("marketing").as_str())));
    assert_eq!(
        d.to_string(),
        format!("permission: `{}` on the left, `{}` on the right", rule("research"), rule("marketing"))
    );

    let other_target = MessageOffer::new("urn:offer:1".parse().unwrap(), "urn:dataset:2".parse().unwrap())
        .permit(Rule::new("use").constrained(atom("purpose", "research")));
    let d = a.terms().diff(&other_target.terms()).unwrap();
    assert_eq!((d.part(), d.left(), d.right()), (Part::Target, Some("urn:dataset:1"), Some("urn:dataset:2")));
    assert_eq!(d.to_string(), "target: `urn:dataset:1` on the left, `urn:dataset:2` on the right");
}

#[test]
fn obligations_and_prohibitions_count_separately() {
    let a = offer().permit(Rule::new("use")).oblige(Rule::new("delete"));
    let b = offer().permit(Rule::new("use")).prohibit(Rule::new("delete"));
    assert_eq!(a.terms().diff(&b.terms()).unwrap().part(), Part::Prohibition);
}
