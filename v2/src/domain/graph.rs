//! The graph the facts make: each fact names the things it is about and the
//! links it states between them. Things and links exist only through facts, so
//! they go when the last fact that names them goes.

use super::fact::Fact;
use super::ontology::{self, Kind, Relation};
use super::text;
use anyhow::{Context, Result, bail, ensure};
use serde::{Serialize, Serializer};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

/// Longest name of a thing, in characters: a name, not a sentence.
const NAME: usize = 80;

/// Between two things, or two links, written on one line.
pub const NEXT: char = ';';

/// Something facts are about, such as `Account: Nordbank account`. Its name
/// makes it what it is (case and punctuation aside).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Thing {
    pub kind: Kind,
    pub name: String,
}

/// What a fact says about how two things relate, by their names:
/// `Gym PAID_FROM Nordbank account`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub from: String,
    pub relation: &'static Relation,
    pub to: String,
}

impl Thing {
    pub fn new(kind: Kind, name: &str) -> Result<Thing> {
        let name = name.trim();
        ensure!(!text::is_blank(name), "a {kind} needs a name");
        ensure!(
            name.chars().count() <= NAME,
            "`{name}` is too long for a name (at most {NAME} characters)"
        );
        ensure!(
            !name.contains(|c: char| c.is_control() || ";<>".contains(c)),
            "`{name}` cannot be a name: it holds `;`, `<`, `>` or a line break"
        );
        let name = name.to_string();
        Ok(Thing { kind, name })
    }

    pub fn key(&self) -> String {
        key(&self.name)
    }
}

/// What makes two names the same thing.
pub fn key(name: &str) -> String {
    text::normalize(name)
}

/// `Kind: Name` as its two parts, or a name alone.
pub fn split(raw: &str) -> (Option<Kind>, &str) {
    let parts = raw.split_once(':');
    match parts.and_then(|(kind, name)| Some((Kind::parse(kind.trim())?, name))) {
        Some((kind, name)) => (Some(kind), name.trim()),
        None => (None, raw.trim()),
    }
}

/// Whether `text` holds `name` as whole words. A single letter such as `I` is
/// in most texts and says nothing; two letters count only as they are written,
/// because `Go` is a name and `go` is not.
pub fn is_named_in(name: &str, text: &str) -> bool {
    match name.trim().chars().count() {
        0 | 1 => false,
        2 => text
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w == name.trim()),
        _ => format!(" {} ", key(text)).contains(&format!(" {} ", key(name))),
    }
}

impl fmt::Display for Thing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.name)
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.from, self.relation.name, self.to)
    }
}

impl Serialize for Thing {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl Serialize for Link {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl Link {
    /// Whether the thing with this key is one of its ends.
    pub fn touches(&self, thing: &str) -> bool {
        key(&self.from) == thing || key(&self.to) == thing
    }
}

/// The things some facts name, by key.
#[derive(Debug, Default, Clone)]
pub struct Things(BTreeMap<String, Thing>);

impl FromIterator<Thing> for Things {
    fn from_iter<T: IntoIterator<Item = Thing>>(iter: T) -> Self {
        let mut things = Self::default();
        for thing in iter {
            things.0.entry(thing.key()).or_insert(thing);
        }
        things
    }
}

impl Things {
    pub fn of(facts: &[Fact]) -> Things {
        let mut things = Things::default();
        for thing in facts.iter().flat_map(|f| &f.about) {
            things.add(thing);
        }
        things
    }

    /// Add `thing`, unless one with its name is there.
    fn add(&mut self, thing: &Thing) {
        self.0.entry(thing.key()).or_insert_with(|| thing.clone());
    }

    pub fn get(&self, name: &str) -> Option<&Thing> {
        self.0.get(&key(name))
    }

    /// The stored spelling of a requested name, or its untyped spelling.
    pub fn spelled<'a>(&'a self, raw: &'a str) -> &'a str {
        let (_, name) = split(raw);
        self.get(name).map_or(name, |thing| thing.name.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Thing> {
        self.0.values()
    }

    /// Read what a caller says a fact is about, each `Kind: Name` or the name
    /// of a thing in here, and the links it states, each `Name RELATION Name`.
    /// Several may stand in one text, with `;` between them.
    pub fn read(&self, about: &[String], links: &[String]) -> Result<(Vec<Thing>, Vec<Link>)> {
        let mut known = Things::default();
        let mut things = Vec::new();
        for raw in parts(about) {
            let mut thing = self.thing(raw)?;
            let first = known.0.entry(thing.key()).or_insert(thing.clone());
            thing.name.clone_from(&first.name);
            things.push(thing);
        }
        // What the fact itself says comes first.
        self.iter().for_each(|thing| known.add(thing));
        let mut read = Vec::new();
        for raw in parts(links) {
            let words = raw.split_whitespace();
            let found = words.clone().find_map(Relation::parse);
            let relation = found.with_context(|| {
                format!(
                    "`{raw}` holds no relation. Write `Name RELATION Name`, with one of {}",
                    ontology::relations(|_| true)
                )
            })?;
            let (from, to) = raw
                .split_once(&format!(" {} ", relation.name))
                .with_context(|| format!("`{raw}` needs a name on both sides"))?;
            let (from, to) = (known.thing(from)?, known.thing(to)?);
            read.push(Link {
                from: from.name.clone(),
                relation,
                to: to.name.clone(),
            });
            things.extend([from, to]);
        }
        Ok((things, read))
    }

    /// Read `Kind: Name`, or the name of a thing in here. The spelling in
    /// here wins.
    pub fn thing(&self, raw: &str) -> Result<Thing> {
        let (kind, name) = split(raw);
        match (kind, self.get(name)) {
            (Some(kind), Some(known)) => Thing::new(kind, &known.name),
            (Some(kind), None) => Thing::new(kind, name),
            (None, Some(known)) => Ok(known.clone()),
            (None, None) => bail!(
                "`{name}` is not stored yet, so write it with its kind, as `Kind: Name`. The \
                 kinds are {}{}",
                ontology::kinds(),
                self.hint(name)
            ),
        }
    }

    /// A sentence that names the things like `name`, if there are any.
    pub fn hint(&self, name: &str) -> String {
        let near: Vec<String> = self.near(name).map(|t| format!("`{t}`")).collect();
        match near.is_empty() {
            true => String::new(),
            false => format!(". Stored things with a similar name: {}", near.join(", ")),
        }
    }

    /// The things whose name is like `name`, but not the same.
    pub fn near(&self, name: &str) -> impl Iterator<Item = &Thing> {
        let name = key(name);
        let near = move |(other, _): &(&String, &Thing)| **other != name && alike(&name, other);
        self.0.iter().filter(near).map(|(_, thing)| thing)
    }
}

/// The items of `texts`, each split at `;`.
fn parts(texts: &[String]) -> impl Iterator<Item = &str> {
    let items = texts.iter().flat_map(|text| text.split(NEXT));
    items.map(str::trim).filter(|item| !item.is_empty())
}

/// Whether two keys look like one name: all words of one are in the other, or
/// they share most pairs of neighbouring letters (a typing error, a space).
fn alike(a: &str, b: &str) -> bool {
    let words = |s: &str| s.split(' ').map(str::to_string).collect::<HashSet<_>>();
    let (wa, wb) = (words(a), words(b));
    if wa.is_subset(&wb) || wb.is_subset(&wa) {
        return true;
    }
    let pairs = |s: &str| {
        let letters: Vec<char> = s.chars().filter(|c| *c != ' ').collect();
        let pairs = letters.windows(2).map(|w| (w[0], w[1]));
        pairs.collect::<HashSet<_>>()
    };
    let (pa, pb) = (pairs(a), pairs(b));
    let shared = pa.intersection(&pb).count();
    // Seven tenths: 2 * shared / (|a| + |b|) ≥ 0.7.
    shared > 0 && 20 * shared >= 7 * (pa.len() + pb.len())
}

/// Check the things and links of all `facts` against the ontology. The
/// messages are for the agent that stores the last one.
pub fn verify(facts: &[Fact]) -> Result<()> {
    let mut things: HashMap<String, &Thing> = HashMap::new();
    let mut single: HashMap<(String, &str), (&Link, &Fact)> = HashMap::new();
    for fact in facts {
        for thing in &fact.about {
            let known = things.entry(thing.key()).or_insert(thing);
            ensure!(
                known.kind == thing.kind,
                "`{}` is stored as `{known}`, and a name has one kind. If `{thing}` is another \
                 thing, give it its own name; if the stored kind is wrong, change it with rename",
                thing.name
            );
        }
        for link in &fact.links {
            let end = |name: &String| {
                let own = fact.about.iter().find(|t| key(&t.name) == key(name));
                own.with_context(|| format!("`{link}`: the fact is not about `{name}`"))
            };
            let (from, to) = (end(&link.from)?, end(&link.to)?);
            ensure!(from.key() != to.key(), "`{link}` joins a thing with itself");
            ensure!(
                link.relation.joins(from.kind, to.kind),
                "`{link}` is not allowed: {} goes {}, and this is `{from}` and `{to}`. A link \
                 from {} to {} can be {}",
                link.relation.name,
                link.relation.ends(),
                from.kind,
                to.kind,
                ontology::relations(|r| r.joins(from.kind, to.kind))
            );
            if link.relation.once {
                let place = (from.key(), link.relation.name);
                let (first, fact) = single.entry(place).or_insert((link, fact));
                ensure!(
                    key(&first.to) == to.key(),
                    "`{link}` is not allowed, because the stored fact “{}” says `{first}`, and \
                     only one {} is. If that has changed, pass the stored text as replaces",
                    fact.text,
                    link.relation.name
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::topic::Topic;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|i| i.to_string()).collect()
    }

    fn fact(text: &str, about: &[&str], links: &[&str]) -> Fact {
        let mut fact = Fact::new(Topic::parse("Home").unwrap(), text, "").unwrap();
        let read = Things::default().read(&list(about), &list(links));
        let (about, links) = read.unwrap();
        fact.tag(about, links);
        fact
    }

    fn shown(items: &[impl ToString]) -> Vec<String> {
        items.iter().map(ToString::to_string).collect()
    }

    fn gym() -> Fact {
        fact(
            "The gym is paid from the Nordbank account.",
            &["Agreement: Gym", "Account: Nordbank account"],
            &["Gym PAID_FROM Nordbank account"],
        )
    }

    #[test]
    fn a_thing_has_a_kind_and_a_short_name() {
        let things = Things::default();
        let thing = things.thing(" account :  Nordbank account ").unwrap();
        assert_eq!(thing.to_string(), "Account: Nordbank account");
        assert_eq!(
            things.thing("Document: ISO: 27001").unwrap().name,
            "ISO: 27001"
        );
        let long = format!("Concept: {}", "a".repeat(NAME + 1));
        for bad in ["Account: ", "Place: --", "Place: a; b", "Place: -->", &long] {
            assert!(things.thing(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stored_thing_is_known_by_its_name_alone() {
        let things = Things::of(&[gym()]);
        for raw in ["NORDBANK account", "Account: nordbank ACCOUNT"] {
            let thing = things.thing(raw).unwrap();
            assert_eq!(thing.to_string(), "Account: Nordbank account", "{raw}");
        }
        let e = things.thing("Nordbnk account").unwrap_err().to_string();
        for part in ["`Kind: Name`", "Person, ", "`Account: Nordbank account`"] {
            assert!(e.contains(part), "{part}: {e}");
        }
        let e = things.thing("Bank: Wise").unwrap_err().to_string();
        assert!(
            e.contains("The kinds are Person") && !e.contains("similar"),
            "{e}"
        );
    }

    #[test]
    fn links_join_things_the_fact_or_the_base_knows() {
        let things = Things::of(&[gym()]);
        let (about, links) = things
            .read(
                &list(&["Organization: Fit GmbH; Person: Anna"]),
                &list(&["gym PROVIDED_BY fit gmbh", "Anna HAS Agreement: Gym"]),
            )
            .unwrap();
        assert_eq!(shown(&links), ["Gym PROVIDED_BY Fit GmbH", "Anna HAS Gym"]);
        let mut read = fact("Text.", &[], &[]);
        read.tag(about, links);
        assert_eq!(
            shown(&read.about),
            ["Person: Anna", "Organization: Fit GmbH", "Agreement: Gym"],
            "the ends of the links are things of the fact, each once, sorted"
        );
        let refused = |link: &str| {
            let e = things.read(&[], &list(&[link])).unwrap_err();
            e.to_string()
        };
        let e = refused("Gym PAYS_WITH Nordbank account");
        assert!(e.contains("no relation") && e.contains("PAID_FROM"), "{e}");
        assert!(refused("Gym PAID_FROM Wise").contains("`Wise` is not stored"));
        assert!(refused("Gym PAID_FROM").contains("both sides"));
    }

    #[test]
    fn similar_names_are_found() {
        let names = ["Nordbank account", "Gym", "C++", "Home Cloud"];
        let names = names.map(|n| format!("Concept: {n}"));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let things = Things::of(&[fact("Text.", &names, &[])]);
        let near = |name| {
            things
                .near(name)
                .map(|t| t.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(near("Nordbank"), ["Nordbank account"]);
        assert_eq!(near("nordbnk acount"), ["Nordbank account"]);
        assert_eq!(near("HomeCloud"), ["Home Cloud"]);
        assert!(near("gym").is_empty(), "the same name is not a similar one");
        assert!(near("Garage").is_empty());
    }

    #[test]
    fn a_text_names_a_thing_with_whole_words() {
        let named = |name: &str, text: &str| is_named_in(name, text);
        assert!(named("Nordbank account", "From my “nordbank Account”."));
        assert!(named("Anna", "Anna's car"));
        assert!(!named("Car", "Carpet"));
        assert!(!named("I", "I am here"));
        // Two letters are often a common word in small letters.
        assert!(named("Go", "I write Go, and Rust."));
        assert!(!named("Go", "I go home."));
    }

    #[test]
    fn the_ontology_refuses_what_breaks_it() {
        assert!(
            verify(&[gym(), gym()]).is_ok(),
            "two facts may say the same"
        );
        let refused = |more: Fact| format!("{:#}", verify(&[gym(), more]).unwrap_err());

        let e = refused(fact("X.", &["Organization: nordbank account"], &[]));
        assert!(
            e.contains("`Account: Nordbank account`") && e.contains("rename"),
            "{e}"
        );
        let e = refused(fact(
            "X.",
            &["Agreement: Rent", "Organization: Wise"],
            &["Rent PAID_FROM Wise"],
        ));
        assert!(
            e.contains("PAID_FROM goes Agreement → Account") && e.contains("can be PROVIDED_BY"),
            "{e}"
        );
        let e = refused(fact(
            "X.",
            &["Agreement: Gym", "Account: Wise"],
            &["Gym PAID_FROM Wise"],
        ));
        assert!(
            e.contains("The gym is paid from the Nordbank account.") && e.contains("replaces"),
            "{e}"
        );
        let two = &["Place: Leeds", "place: leeds", "Concept: LEEDS"];
        let e = refused(fact("X.", two, &[]));
        assert!(
            e.contains("`Place: Leeds`") && e.contains("`Concept: Leeds`"),
            "{e}"
        );
        let e = refused(fact("X.", &["Concept: A"], &["A PART_OF A"]));
        assert!(e.contains("itself"), "{e}");
        let mut loose = gym();
        loose.about.pop();
        assert!(refused(loose).contains("not about"));
    }
}
