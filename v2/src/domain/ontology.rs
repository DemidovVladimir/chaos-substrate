//! The ontology: the kinds a thing can have, and the relations that may join
//! two things. This table is its only definition; the help texts, the checks
//! and the labels in the database all come from it.

use Kind::*;
use std::fmt;

/// What a thing is. Every thing has exactly one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Person,
    Organization,
    Project,
    Object,
    Account,
    Agreement,
    Service,
    Place,
    Document,
    Concept,
}

/// Every kind, with what belongs to it.
pub const KINDS: [(Kind, &str); 10] = [
    (Person, "a human, a pet or an AI persona"),
    (Organization, "a company, authority, school, bank or team"),
    (
        Project,
        "work with a goal: a product, a repository, a move, a trip",
    ),
    (
        Object,
        "a physical thing: a car, a phone, a server, a medicine",
    ),
    (Account, "a bank account, card, login or wallet"),
    (
        Agreement,
        "what binds two sides or is paid regularly: a contract, insurance, subscription, \
         membership, loan, fee or tax",
    ),
    (
        Service,
        "software or a website: an app, API, tool, operating system, programming language or domain",
    ),
    (Place, "a country, city, address or room"),
    (Document, "a file, letter, certificate, licence or page"),
    (
        Concept,
        "anything else: a skill, illness, habit, rule or topic",
    ),
];

const ANY: &[Kind] = &[
    Person,
    Organization,
    Project,
    Object,
    Account,
    Agreement,
    Service,
    Place,
    Document,
    Concept,
];

/// How one thing relates to another, and which kinds it may join.
#[derive(Debug, PartialEq, Eq)]
pub struct Relation {
    pub name: &'static str,
    pub from: &'static [Kind],
    pub to: &'static [Kind],
    /// What the name does not say by itself.
    pub note: &'static str,
    /// A thing has this relation to one other thing at most.
    pub once: bool,
}

const fn relation(
    name: &'static str,
    from: &'static [Kind],
    to: &'static [Kind],
    note: &'static str,
) -> Relation {
    Relation {
        name,
        from,
        to,
        note,
        once: false,
    }
}

/// Every relation, the general ones last. The last one joins anything, so no
/// fact is kept out.
pub static RELATIONS: [Relation; 19] = [
    relation("FAMILY_OF", &[Person], &[Person], ""),
    relation("WORKS_AT", &[Person], &[Organization, Project], "now"),
    relation(
        "WAS_AT",
        &[Person],
        &[Organization, Project],
        "a past job or a school",
    ),
    relation(
        "PROVIDED_BY",
        &[Object, Account, Agreement, Service, Document],
        &[Person, Organization],
        "",
    ),
    Relation {
        once: true,
        ..relation("PAID_FROM", &[Agreement], &[Account], "")
    },
    relation("PAID_INTO", &[Agreement], &[Account], ""),
    relation("RUNS_ON", &[Project, Service], &[Object, Service], ""),
    relation(
        "CONNECTED_TO",
        &[Object, Account, Service],
        &[Object, Account, Service],
        "",
    ),
    relation(
        "OWNS",
        &[Person, Organization],
        &[
            Object,
            Account,
            Organization,
            Project,
            Service,
            Place,
            Person,
        ],
        "a Person only when it is a pet",
    ),
    relation(
        "HAS",
        &[Person, Organization, Project, Object, Place],
        &[Agreement, Document, Concept],
        "",
    ),
    relation(
        "USES",
        &[Person, Organization, Project, Service, Object],
        &[Project, Object, Account, Service, Document, Concept],
        "",
    ),
    relation("RESPONSIBLE_FOR", &[Person, Organization], ANY, ""),
    relation("COVERS", &[Agreement], ANY, ""),
    relation("APPLIES_TO", &[Agreement, Document, Concept], ANY, ""),
    relation("LOCATED_IN", ANY, &[Place, Object, Service], ""),
    relation("PART_OF", ANY, ANY, ""),
    relation("DEPENDS_ON", ANY, ANY, ""),
    relation("REPLACES", ANY, ANY, ""),
    relation("RELATED_TO", ANY, ANY, "when no other fits"),
];

impl Kind {
    /// The kind called `name`, case aside.
    pub fn parse(name: &str) -> Option<Kind> {
        let called = |kind: &&Kind| kind.to_string().eq_ignore_ascii_case(name);
        ANY.iter().find(called).copied()
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl Relation {
    pub fn parse(name: &str) -> Option<&'static Relation> {
        RELATIONS.iter().find(|r| r.name == name)
    }

    /// Whether it may lead from a thing of kind `from` to one of kind `to`.
    pub fn joins(&self, from: Kind, to: Kind) -> bool {
        self.from.contains(&from) && self.to.contains(&to)
    }

    /// The kinds it joins: `Person → Organization/Project`.
    pub fn ends(&self) -> String {
        format!("{} → {}", any_of(self.from), any_of(self.to))
    }
}

/// `kinds` in one word: `Person/Organization`.
fn any_of(kinds: &[Kind]) -> String {
    if kinds == ANY {
        return "anything".into();
    }
    let names: Vec<String> = kinds.iter().map(Kind::to_string).collect();
    names.join("/")
}

/// Every kind's name, `Person, Organization, …`.
pub fn kinds() -> String {
    ANY.iter()
        .map(Kind::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The names of the relations `wanted` picks.
pub fn relations(wanted: impl Fn(&Relation) -> bool) -> String {
    let picked = RELATIONS.iter().filter(|r| wanted(r)).map(|r| r.name);
    picked.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_described_once_and_found_by_its_name() {
        let described: Vec<Kind> = KINDS.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(described, ANY);
        assert_eq!(Kind::parse("account"), Some(Account));
        assert_eq!(Kind::parse("Bank"), None);
        assert!(kinds().starts_with("Person, Organization, "));
    }

    #[test]
    fn a_relation_joins_only_its_kinds() {
        let paid = Relation::parse("PAID_FROM").unwrap();
        assert!(paid.joins(Agreement, Account) && paid.once);
        assert!(!paid.joins(Account, Agreement));
        assert!(!paid.joins(Agreement, Organization));
        assert_eq!(paid.ends(), "Agreement → Account");
        let works = Relation::parse("WORKS_AT").unwrap();
        assert_eq!(works.ends(), "Person → Organization/Project");
        assert_eq!(Relation::parse("PAYS"), None);
        // What agents missed when they tagged 314 real facts.
        for (from, relation, to) in [
            (Person, "USES", Project),
            (Document, "LOCATED_IN", Object),
            (Agreement, "PAID_INTO", Account),
            (Person, "WAS_AT", Organization),
            (Person, "OWNS", Person), // a pet
        ] {
            let relation = Relation::parse(relation).expect(relation);
            assert!(relation.joins(from, to), "{}", relation.name);
        }
    }

    #[test]
    fn some_relation_joins_any_two_things() {
        let last = RELATIONS.last().unwrap();
        for from in ANY {
            assert!(ANY.iter().all(|to| last.joins(*from, *to)), "{from}");
        }
        assert_eq!(last.ends(), "anything → anything");
        let fit = relations(|r| r.joins(Agreement, Organization));
        assert!(
            fit.contains("PROVIDED_BY") && !fit.contains("PAID_FROM"),
            "{fit}"
        );
    }
}
