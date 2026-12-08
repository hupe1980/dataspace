//! The refusal index and the state tables on the site are generated from the crate: this test
//! renders them and fails when a page differs. `BLESS=1 cargo test --test site_pages` rewrites
//! the pages.

use std::fmt::Write as _;

use dataspace::{Code, Protocol, Role, negotiation, transfer};

const PROTOCOLS: [Protocol; 4] =
    [Protocol::Negotiation, Protocol::Transfer, Protocol::Catalog, Protocol::Version];

fn refusal_index() -> String {
    let mut out = String::from(
        "| Code | Status | The peer reads | Clause: negotiation · transfer · catalog · version |\n|---|---|---|---|\n",
    );
    for code in Code::ALL {
        let mut clauses: Vec<String> = Vec::new();
        for p in PROTOCOLS {
            let spec = code.spec(p);
            let link = format!("[§{}]({})", spec.section(), spec.url());
            if clauses.last() != Some(&link) {
                clauses.push(link);
            }
        }
        let reads = if code.peer_code() == code {
            code.peer_reason().to_owned()
        } else {
            format!("`{}`: {}", code.peer_code(), code.peer_reason())
        };
        writeln!(out, "| `{code}` | {} | {reads} | {} |", code.status(), clauses.join(" · ")).unwrap();
    }
    out
}

/// One transition: (role, from, received, message, to).
type Edge = (Role, Option<&'static str>, bool, &'static str, &'static str);

fn matrix(title: &str, states: &[&'static str], messages: &[&'static str], edges: &[Edge]) -> String {
    let mut out = String::new();
    for role in Role::ALL {
        writeln!(out, "### {title}: {role}\n").unwrap();
        write!(out, "| State |").unwrap();
        for m in messages {
            write!(out, " {m} |").unwrap();
        }
        out.push_str("\n|---|");
        out.push_str(&"---|".repeat(messages.len()));
        out.push('\n');
        let starts = std::iter::once(None).chain(states.iter().map(|s| Some(*s)));
        for from in starts {
            let mut cells = Vec::new();
            for m in messages {
                let mut cell: Vec<(&str, String)> = Vec::new();
                for (_, _, received, _, to) in
                    edges.iter().filter(|(r, f, _, msg, _)| *r == role && *f == from && msg == m)
                {
                    let arrow = if *received { "⇠" } else { "⇢" };
                    match cell.iter_mut().find(|(t, _)| t == to) {
                        Some((_, arrows)) => arrows.push_str(arrow),
                        None => cell.push((to, arrow.to_owned())),
                    }
                }
                let cell: Vec<String> =
                    cell.into_iter().map(|(to, arrows)| format!("{arrows} {to}")).collect();
                cells.push(cell.join("<br>"));
            }
            if cells.iter().all(String::is_empty) {
                continue;
            }
            writeln!(out, "| {} | {} |", from.unwrap_or("(none)"), cells.join(" | ")).unwrap();
        }
        out.push('\n');
    }
    out
}

fn state_tables() -> String {
    let n: Vec<Edge> = negotiation::TABLE
        .iter()
        .map(|r| {
            let (received, m) = match r.cause {
                negotiation::Cause::Received(m) => (true, m),
                negotiation::Cause::Sent(m) => (false, m),
            };
            (r.role, r.from.map(negotiation::State::as_str), received, m.as_str(), r.to.as_str())
        })
        .collect();
    let t: Vec<Edge> = transfer::TABLE
        .iter()
        .map(|r| {
            let (received, m) = match r.cause {
                transfer::Cause::Received(m) => (true, m),
                transfer::Cause::Sent(m) => (false, m),
            };
            (r.role, r.from.map(transfer::State::as_str), received, m.as_str(), r.to.as_str())
        })
        .collect();
    let mut out = String::new();
    out.push_str(&matrix(
        "Contract negotiation",
        &negotiation::State::ALL.map(negotiation::State::as_str),
        &negotiation::MessageKind::ALL.map(negotiation::MessageKind::as_str),
        &n,
    ));
    out.push_str(&matrix(
        "Transfer process",
        &transfer::State::ALL.map(transfer::State::as_str),
        &transfer::MessageKind::ALL.map(transfer::MessageKind::as_str),
        &t,
    ));
    out.trim_end().to_owned() + "\n"
}

/// Replaces the generated region of `page` with `body`, or fails naming the page.
fn check(page: &str, body: &str) {
    let path = format!("{}/site/content/docs/{page}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap();
    let (start, end) =
        ("<!-- generated: do not edit; BLESS=1 cargo test --test site_pages -->\n", "<!-- /generated -->");
    let a = text.find(start).unwrap_or_else(|| panic!("{page}: no generated region")) + start.len();
    let b = text[a..].find(end).unwrap() + a;
    let want = format!("{}{body}{}", &text[..a], &text[b..]);
    if want != text {
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&path, want).unwrap();
        } else {
            panic!("site/content/docs/{page} is out of date: run `BLESS=1 cargo test --test site_pages`");
        }
    }
}

#[test]
fn the_refusal_index_is_current() {
    check("refusals.md", &refusal_index());
}

#[test]
fn the_state_tables_are_current() {
    check("state-machines.md", &state_tables());
}
