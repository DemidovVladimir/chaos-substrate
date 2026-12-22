//! The store: one Relate database file in the knowledge base's folder, and
//! the Markdown copy next to it.
//!
//! The graph is `(:Fact {print, text, topic, words, added})` with
//! `(:Fact)-[:REPLACED]->(:Past {text, until})`. One full-text index covers
//! both, so a search that hits an earlier version leads to the current fact.
//! What the facts are about is `(:Fact)-[:ABOUT]->(:Thing:Account {key,
//! name})`, with the thing's kind as its second label, and a link is
//! `(:Thing)-[:PAID_FROM {fact}]->(:Thing)`, with the print of the fact that
//! states it. The ontology is checked before a change is written
//! ([`graph::verify`]): Relate's own ontology feature is a preview, and there
//! a relation joins exactly two kinds.
//!
//! A change writes a new file with every fact, which then takes the old
//! file's place in one step. So a reader never waits for a writer (at most it
//! reads again), a process killed at any moment leaves the old file or the
//! new one, and nothing of a removed fact stays behind. (Relate 1.7.0 can
//! also change a file in place, but then removed texts stay in its unused
//! pages, and a process killed while it closes the file leaves one that does
//! not open again until it is repaired.)

use super::markdown::MarkdownCopy;
use crate::domain::fact::{Fact, Moment, Past, Row};
use crate::domain::graph::{self, Link, Thing, Things};
use crate::domain::ontology::{Kind, Relation};
use crate::domain::topic::Topic;
use crate::ports::{Edit, Facts, Lookup, Saved, ThingScope};
use anyhow::{Context, Result, bail, ensure};
use relate::{Connection, Database, OpenMode, OpenOptions, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What a new file gets first.
const SCHEMA: [&str; 3] = [
    "CREATE CONSTRAINT fact_print IF NOT EXISTS FOR (f:Fact) REQUIRE f.print IS UNIQUE",
    "CREATE CONSTRAINT thing_key IF NOT EXISTS FOR (t:Thing) REQUIRE t.key IS UNIQUE",
    "CREATE FULLTEXT INDEX words IF NOT EXISTS FOR (n:Fact|Past) \
     ON EACH [n.text, n.topic, n.words] \
     OPTIONS {indexConfig: {`fulltext.analyzer`: 'english'}}",
];

const PUT: &str = "UNWIND $facts AS r \
     CREATE (f:Fact {print: r.print, text: r.text, topic: r.topic, words: r.words, added: r.added}) \
     WITH f, r UNWIND r.replaced AS p \
     CREATE (f)-[:REPLACED]->(:Past {text: p.text, until: p.until})";

const PUT_THINGS: &str = "UNWIND $things AS t \
     CREATE (n:Thing {key: t.key, name: t.name}) SET n:$(t.kind)";

const PUT_ABOUT: &str = "UNWIND $about AS a \
     MATCH (f:Fact {print: a.fact}), (t:Thing {key: a.thing}) CREATE (f)-[:ABOUT]->(t)";

const PUT_LINKS: &str = "UNWIND $links AS l \
     MATCH (a:Thing {key: l.from}), (b:Thing {key: l.to}) \
     CREATE (a)-[:$(l.relation) {fact: l.fact}]->(b)";

const FACTS: &str = "MATCH (f:Fact) OPTIONAL MATCH (f)-[:REPLACED]->(p:Past) \
     RETURN f.print, f.topic, f.text, f.words, f.added, collect(p.text), collect(p.until)";

const ABOUT: &str = "MATCH (f:Fact)-[:ABOUT]->(t:Thing) RETURN f.print, labels(t), t.name";

const LINKS: &str = "MATCH (a:Thing)-[l]->(b:Thing) RETURN l.fact, a.name, type(l), b.name";

const EXACT_FACT: &str = "MATCH (f:Fact {print: $print}) OPTIONAL MATCH (f)-[:REPLACED]->(p:Past) \
     RETURN f.print, f.topic, f.text, f.words, f.added, collect(p.text), collect(p.until)";

const EXACT_ABOUT: &str = "MATCH (f:Fact {print: $print})-[:ABOUT]->(t:Thing) \
     RETURN f.print, labels(t), t.name";

// Both endpoints of each link belong to the owning fact (graph::verify).
const EXACT_LINKS: &str = "MATCH (f:Fact {print: $print})-[:ABOUT]->(a:Thing)-[l]->(b:Thing) \
     WHERE l.fact = $print RETURN f.print, a.name, type(l), b.name";

/// Looks at the words of facts and earlier versions, then steps from an
/// earlier version to its fact. A fact counts with its best match. Count the
/// matched nodes before expanding all earlier versions for display.
const SEARCH: &str = "MATCH (n:Fact|Past) \
     SEARCH n IN (FULLTEXT INDEX words FOR $words LIMIT $hits) SCORE AS s \
     OPTIONAL MATCH (now:Fact)-[:REPLACED]->(n) \
     WITH coalesce(now, n) AS f, max(s) AS score, count(*) AS matches \
     OPTIONAL MATCH (f)-[:REPLACED]->(p:Past) \
     RETURN score, f.topic, f.text, collect(p.text), collect(p.until), matches";

/// The knowledge base in one folder.
pub struct Store {
    /// `<folder>/.chaos-kb`.
    home: PathBuf,
    copy: MarkdownCopy,
    /// Whether a missing database may be made although its copy is there.
    restoring: bool,
}

impl Store {
    /// The store of the existing folder `folder`. Opens nothing yet.
    pub fn new(folder: &Path) -> Result<Store> {
        let folder = fs::canonicalize(folder)
            .with_context(|| format!("folder {} not found", folder.display()))?;
        ensure!(folder.is_dir(), "{} is not a folder", folder.display());
        Ok(Store {
            home: folder.join(".chaos-kb"),
            copy: MarkdownCopy::new(&folder),
            restoring: false,
        })
    }

    /// The same store, allowed to start a new database in a folder that holds
    /// only the Markdown copy of a lost one.
    pub fn restoring(self) -> Store {
        Store {
            restoring: true,
            ..self
        }
    }

    /// The database file of the knowledge base in `folder`.
    pub fn file(folder: &Path) -> PathBuf {
        folder.join(".chaos-kb").join("facts.rl")
    }

    fn database(&self) -> PathBuf {
        self.home.join("facts.rl")
    }

    /// Run `query` on the database, read-only; `None` when there is no
    /// database yet.
    fn read<T>(&self, query: impl Fn(&mut Connection) -> Result<T>) -> Result<Option<T>> {
        let file = self.database();
        if !file.exists() {
            // An app that still has the old settings would see an empty
            // knowledge base here, and store new facts beside the notes.
            ensure!(
                !self.home.join("index.redb").exists(),
                "{} belongs to chaos-kb 2: take its notes into a new folder with \
                 `chaos-kb --vault <new folder> import <this folder>`, and name \
                 the new folder in the settings of the app",
                self.home.display()
            );
            if !self.restoring && self.copy.exists()? {
                bail!(
                    "the database {} is missing, but its Markdown copy is here: \
                     `chaos-kb import <this folder>` makes the database again from it",
                    file.display()
                );
            }
            return Ok(None);
        }
        let path = path_text(&file)?;
        loop {
            let before = fs::metadata(&file)?.modified()?;
            let answer = Database::open_read_only(path)
                .with_context(|| format!("opening {}", file.display()))
                .and_then(|database| query(&mut database.connect()?));
            // Relate refuses a file that is swapped while it opens it. Then
            // the new file is there to read.
            if answer.is_ok() || fs::metadata(&file)?.modified()? == before {
                return answer.map(Some);
            }
        }
    }

    /// Make the database file `new` with `facts`, and read them back from it.
    fn write(new: &Path, facts: &[Fact]) -> Result<Vec<Fact>> {
        let database = Database::open_with(
            path_text(new)?,
            OpenOptions {
                checkpoint_interval: Some(Duration::ZERO),
                ..OpenOptions::with_mode(OpenMode::Writable)
            },
        )?;
        let mut db = database.connect()?;
        for statement in SCHEMA {
            db.query(statement)?;
        }
        let mut clock = SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros() as i64;
        let rows = facts.iter().map(|f| row(f, &mut clock)).collect();
        db.query_with_params(PUT, params([("facts", list(rows))]))?;
        put_graph(&mut db, facts)?;
        all(&mut db)
    }
}

impl Facts for Store {
    fn all(&self) -> Result<Vec<Fact>> {
        Ok(self.read(all)?.unwrap_or_default())
    }

    fn topic_rows(&self, topics: &[Topic]) -> Result<Vec<Row>> {
        Ok(self.read(|db| topic_rows(db, topics))?.unwrap_or_default())
    }

    fn known_things(&self) -> Result<Things> {
        Ok(self.read(known_things)?.unwrap_or_default())
    }

    fn thing_scope(&self, names: &[String], limit: usize) -> Result<ThingScope> {
        Ok(self
            .read(|db| thing_scope(db, names, limit))?
            .unwrap_or_default())
    }

    fn lookup(&self, print: &str, terms: &[String], limit: usize) -> Result<Lookup> {
        let found = self.read(|db| match exact(db, print)? {
            Some(fact) => Ok(Lookup::Known(fact)),
            None => Ok(Lookup::Similar(search(db, terms, limit)?)),
        })?;
        Ok(found.unwrap_or_else(|| Lookup::Similar(Vec::new())))
    }

    fn search(&self, terms: &[String], limit: usize) -> Result<Vec<Row>> {
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        Ok(self
            .read(|db| search(db, terms, limit))?
            .unwrap_or_default())
    }

    fn change(&self, decide: &dyn Fn(&[Fact]) -> Result<Edit>) -> Result<Saved> {
        fs::create_dir_all(&self.home)
            .with_context(|| format!("making {}", self.home.display()))?;
        // Held until this function returns; the next writer waits here.
        let lock = fs::File::create(self.home.join("lock")).context("opening the lock")?;
        lock.lock().context("waiting for the lock")?;
        let mut facts = self.all()?;
        let edit = decide(&facts)?;
        if edit.is_empty() {
            return Ok(Saved::default());
        }
        facts.retain(|f| !edit.remove.contains(&f.fingerprint()));
        facts.extend(edit.put);
        graph::verify(&facts)?;
        let (file, new) = (self.database(), self.home.join("new.rl"));
        // What a killed writer left behind.
        if new.exists() {
            fs::remove_file(&new).context("deleting an unfinished change")?;
        }
        let facts = Store::write(&new, &facts).context("nothing was changed")?;
        fs::File::open(&new)?.sync_all()?;
        fs::rename(&new, &file)?;
        // From here the change is made.
        let after = fs::File::open(&self.home)
            .and_then(|folder| folder.sync_all())
            .map_err(anyhow::Error::from)
            .and_then(|()| self.copy.write(&facts));
        Ok(Saved {
            warning: after.err().map(|e| {
                format!("the change is stored, but the Markdown copy is not up to date: {e:#}")
            }),
        })
    }
}

/// Search within the already-open snapshot, including the full history window.
fn search(db: &mut Connection, terms: &[String], limit: usize) -> Result<Vec<Row>> {
    if terms.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let initial_window = i64::try_from(limit).unwrap_or(i64::MAX / 2).min(10_000) * 2 + 1;
    let words = text(&terms.join(" "));
    let mut window = initial_window;
    let rows = loop {
        let rows = db
            .query_with_params(
                SEARCH,
                params([("words", words.clone()), ("hits", Value::Int(window))]),
            )?
            .rows;
        if rows.len() >= limit || window == i64::MAX {
            break rows;
        }
        // A full index window can collapse to only a few facts.
        // An incomplete window means the index exhausted its matches.
        let scanned = rows.iter().try_fold(0, |total, row| match row.get(5) {
            Some(Value::Int(count)) => Ok(total + count),
            other => bail!("the search gave {other:?} as a match count"),
        })?;
        if scanned < window {
            break rows;
        }
        window = window.saturating_mul(2);
    };
    let hit = |r: &Vec<Value>| -> Result<(f64, Row)> {
        let past = past(r.get(3), r.get(4))?;
        let hit = Row {
            topic: Topic::parse(string(r.get(1))?)?,
            text: string(r.get(2))?.to_string(),
            replaced: past.into_iter().map(|p| p.text).collect(),
        };
        Ok((number(r.first())?, hit))
    };
    let mut found = rows.iter().map(hit).collect::<Result<Vec<_>>>()?;
    // Sorted here, so that equal scores always come in the same order.
    found.sort_by(|(a, x), (b, y)| {
        let place = (&x.topic, &x.text).cmp(&(&y.topic, &y.text));
        b.total_cmp(a).then(place)
    });
    Ok(found.into_iter().take(limit).map(|(_, row)| row).collect())
}

/// Every fact, by topic, then by age.
fn all(db: &mut Connection) -> Result<Vec<Fact>> {
    let about = decode_about(db.query(ABOUT)?.rows)?;
    let links = decode_links(db.query(LINKS)?.rows)?;
    let facts = db.query(FACTS)?.rows;
    decode_facts(facts, about, links)
}

/// Decode only the fields that occur in an answer, with its sorting keys.
fn answer_rows(rows: Vec<Vec<Value>>) -> Result<Vec<(String, Moment, Row)>> {
    rows.into_iter()
        .map(|r| {
            let answer = Row {
                topic: Topic::parse(string(r.get(1))?)?,
                text: string(r.get(2))?.to_string(),
                replaced: past(r.get(4), r.get(5))?
                    .into_iter()
                    .map(|p| p.text)
                    .collect(),
            };
            Ok((string(r.first())?.to_string(), moment(r.get(3))?, answer))
        })
        .collect()
}

const TOPIC_ROWS: &str = "MATCH (f:Fact) WHERE f.topic IN $topics     OPTIONAL MATCH (f)-[:REPLACED]->(p:Past)     RETURN f.print, f.topic, f.text, f.added, collect(p.text), collect(p.until)";
const SELECTED_ROWS: &str = "UNWIND $prints AS print MATCH (f:Fact {print: print})     OPTIONAL MATCH (f)-[:REPLACED]->(p:Past)     RETURN f.print, f.topic, f.text, f.added, collect(p.text), collect(p.until)";

fn topic_rows(db: &mut Connection, topics: &[Topic]) -> Result<Vec<Row>> {
    let mut matching = Vec::new();
    for row in db.query("MATCH (f:Fact) RETURN DISTINCT f.topic")?.rows {
        let stored = string(row.first())?;
        let topic = Topic::parse(stored)?;
        if topics.iter().any(|wanted| topic.is_in(wanted)) {
            matching.push(text(stored));
        }
    }
    if matching.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows = answer_rows(
        db.query_with_params(TOPIC_ROWS, params([("topics", list(matching))]))?
            .rows,
    )?;
    rows.sort_by(|(_, age_a, a), (_, age_b, b)| {
        (&a.topic, age_a, &a.text).cmp(&(&b.topic, age_b, &b.text))
    });
    Ok(rows.into_iter().map(|(_, _, row)| row).collect())
}

fn known_things(db: &mut Connection) -> Result<Things> {
    db.query("MATCH (t:Thing) RETURN labels(t), t.name")?
        .rows
        .iter()
        .map(|row| decode_thing(row.first(), row.get(1)))
        .collect()
}

// ABOUT uses the existing unique thing key. Text-only matches still use the
// domain's exact Unicode/punctuation/case rules on the current fact text.
fn thing_scope(db: &mut Connection, names: &[String], limit: usize) -> Result<ThingScope> {
    let keys: BTreeSet<String> = names
        .iter()
        .map(|raw| graph::key(graph::split(raw).1))
        .collect();
    let arguments = params([("keys", list(keys.iter().map(|key| text(key)).collect()))]);
    let matched: Things = db
        .query_with_params(
            "UNWIND $keys AS key MATCH (t:Thing {key: key}) RETURN labels(t), t.name",
            arguments.clone(),
        )?
        .rows
        .iter()
        .map(|row| decode_thing(row.first(), row.get(1)))
        .collect::<Result<_>>()?;
    // Similar-name suggestions need the full names catalogue only on a miss.
    let known = if matched.iter().count() == keys.len() {
        matched
    } else {
        known_things(db)?
    };
    let names: Vec<&str> = names.iter().map(|raw| known.spelled(raw)).collect();
    let about: BTreeSet<String> = db.query_with_params(
        "UNWIND $keys AS key MATCH (t:Thing {key: key})<-[:ABOUT]-(f:Fact) RETURN DISTINCT f.print", arguments.clone())?.rows.iter()
        .map(|row| string(row.first()).map(str::to_owned)).collect::<Result<_>>()?;
    let links = decode_links(db.query_with_params(
        "MATCH (a:Thing)-[l]->(b:Thing) WHERE a.key IN $keys OR b.key IN $keys RETURN l.fact, a.name, type(l), b.name", arguments)?.rows)?
        .into_values().flatten().collect();

    // Materialize only current text and ordering metadata. History is loaded
    // for the first `limit` after explicit ABOUT hits and text-only matches.
    let mut candidates = Vec::new();
    for row in db
        .query("MATCH (f:Fact) RETURN f.print, f.topic, f.text, f.added")?
        .rows
    {
        let print = string(row.first())?;
        let body = string(row.get(2))?;
        let explicit = about.contains(print);
        if explicit || names.iter().any(|name| graph::is_named_in(name, body)) {
            candidates.push((
                !explicit,
                Topic::parse(string(row.get(1))?)?,
                moment(row.get(3))?,
                body.to_string(),
                print.to_string(),
            ));
        }
    }
    candidates.sort();
    let total = candidates.len();
    let prints: Vec<String> = candidates
        .into_iter()
        .take(limit)
        .map(|(_, _, _, _, print)| print)
        .collect();
    let mut facts = Vec::new();
    if !prints.is_empty() {
        let mut rows: HashMap<_, _> = answer_rows(
            db.query_with_params(
                SELECTED_ROWS,
                params([(
                    "prints",
                    list(prints.iter().map(|print| text(print)).collect()),
                )]),
            )?
            .rows,
        )?
        .into_iter()
        .map(|(print, _, row)| (print, row))
        .collect();
        for print in prints {
            facts.push(
                rows.remove(&print)
                    .context("selected fact missing from the snapshot")?,
            );
        }
    }
    Ok(ThingScope {
        known,
        links,
        facts,
        total,
    })
}

/// A fingerprint seek loads metadata only when the current fact exists.
fn exact(db: &mut Connection, print: &str) -> Result<Option<Fact>> {
    let key = params([("print", text(print))]);
    let facts = db.query_with_params(EXACT_FACT, key.clone())?.rows;
    if facts.is_empty() {
        return Ok(None);
    }
    ensure!(
        facts.len() == 1,
        "the database holds a duplicate fingerprint"
    );
    let about = decode_about(db.query_with_params(EXACT_ABOUT, key.clone())?.rows)?;
    let links = decode_links(db.query_with_params(EXACT_LINKS, key)?.rows)?;
    Ok(decode_facts(facts, about, links)?.pop())
}

/// Both read paths share the same decoding and canonical metadata order.
fn decode_thing(labels: Option<&Value>, name: Option<&Value>) -> Result<Thing> {
    let labels = items(labels)?
        .iter()
        .map(|label| string(Some(label)))
        .collect::<Result<Vec<_>>>()?;
    let kind = labels.iter().find_map(|label| Kind::parse(label));
    Ok(Thing {
        kind: kind.with_context(|| format!("the database holds a thing labelled {labels:?}"))?,
        name: string(name)?.to_string(),
    })
}

fn decode_about(about_rows: Vec<Vec<Value>>) -> Result<HashMap<String, Vec<Thing>>> {
    let mut about: HashMap<String, Vec<Thing>> = HashMap::new();
    for r in about_rows {
        let thing = decode_thing(r.get(1), r.get(2))?;
        let print = string(r.first())?.to_string();
        about.entry(print).or_default().push(thing);
    }
    Ok(about)
}

fn decode_links(link_rows: Vec<Vec<Value>>) -> Result<HashMap<String, Vec<Link>>> {
    let mut links: HashMap<String, Vec<Link>> = HashMap::new();
    for r in link_rows {
        let name = string(r.get(2))?;
        let link = Link {
            from: string(r.get(1))?.to_string(),
            relation: Relation::parse(name)
                .with_context(|| format!("the database holds a link of type {name}"))?,
            to: string(r.get(3))?.to_string(),
        };
        let print = string(r.first())?.to_string();
        links.entry(print).or_default().push(link);
    }
    Ok(links)
}

fn decode_facts(
    fact_rows: Vec<Vec<Value>>,
    mut about: HashMap<String, Vec<Thing>>,
    mut links: HashMap<String, Vec<Link>>,
) -> Result<Vec<Fact>> {
    let mut facts = Vec::new();
    for r in fact_rows {
        let print = string(r.first())?;
        let mut fact = Fact {
            topic: Topic::parse(string(r.get(1))?)?,
            text: string(r.get(2))?.to_string(),
            words: string(r.get(3))?.to_string(),
            about: Vec::new(),
            links: Vec::new(),
            added: Some(moment(r.get(4))?),
            replaced: past(r.get(5), r.get(6))?,
        };
        fact.tag(
            about.remove(print).unwrap_or_default(),
            links.remove(print).unwrap_or_default(),
        );
        facts.push(fact);
    }
    facts.sort_by(|a, b| (&a.topic, a.added, &a.text).cmp(&(&b.topic, b.added, &b.text)));
    Ok(facts)
}

/// Write the things of `facts`, what each fact is about, and the links.
fn put_graph(db: &mut Connection, facts: &[Fact]) -> Result<()> {
    let things = Things::of(facts);
    let things = things.iter().map(|t| {
        map([
            ("key", text(&t.key())),
            ("name", text(&t.name)),
            ("kind", text(&t.kind.to_string())),
        ])
    });
    db.query_with_params(PUT_THINGS, params([("things", list(things.collect()))]))?;
    let (mut about, mut links) = (Vec::new(), Vec::new());
    for fact in facts {
        let print = text(&fact.fingerprint());
        let things = fact.about.iter();
        about.extend(things.map(|t| map([("fact", print.clone()), ("thing", text(&t.key()))])));
        links.extend(fact.links.iter().map(|l| {
            map([
                ("fact", print.clone()),
                ("from", text(&graph::key(&l.from))),
                ("relation", text(l.relation.name)),
                ("to", text(&graph::key(&l.to))),
            ])
        }));
    }
    db.query_with_params(PUT_ABOUT, params([("about", list(about))]))?;
    db.query_with_params(PUT_LINKS, params([("links", list(links))]))?;
    Ok(())
}

/// Earlier versions from their collected texts and times, oldest first.
fn past(texts: Option<&Value>, times: Option<&Value>) -> Result<Vec<Past>> {
    let past = items(texts)?.iter().zip(items(times)?);
    let mut replaced = past
        .map(|(text, until)| {
            let text = string(Some(text))?.to_string();
            let until = Some(moment(Some(until))?);
            Ok(Past { text, until })
        })
        .collect::<Result<Vec<Past>>>()?;
    replaced.sort_by_key(|p| p.until);
    Ok(replaced)
}

/// A fact as [`PUT`] takes it. Each time that is missing gets the next tick
/// of `clock`, so facts stored together keep their order.
fn row(fact: &Fact, clock: &mut i64) -> Value {
    let mut time = |known: Option<Moment>| {
        *clock += 1;
        Value::Int(known.map_or(*clock, |m| m.0))
    };
    let added = time(fact.added);
    let replaced = fact.replaced.iter();
    let replaced = replaced.map(|p| map([("text", text(&p.text)), ("until", time(p.until))]));
    map([
        ("replaced", list(replaced.collect())),
        ("print", text(&fact.fingerprint())),
        ("text", text(&fact.text)),
        ("topic", text(fact.topic.as_str())),
        ("words", text(&fact.words)),
        ("added", added),
    ])
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not valid UTF-8", path.display()))
}

fn params<const N: usize>(pairs: [(&str, Value); N]) -> BTreeMap<String, Value> {
    pairs.map(|(key, value)| (key.to_string(), value)).into()
}

fn map<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Map(Arc::new(params(pairs).into_iter().collect()))
}

fn list(values: Vec<Value>) -> Value {
    Value::List(Arc::new(values))
}

fn text(value: &str) -> Value {
    Value::String(value.into())
}

fn string(value: Option<&Value>) -> Result<&str> {
    match value {
        Some(Value::String(s)) => Ok(s),
        other => bail!("the database holds {other:?} where a text belongs"),
    }
}

fn moment(value: Option<&Value>) -> Result<Moment> {
    match value {
        Some(Value::Int(n)) => Ok(Moment(*n)),
        other => bail!("the database holds {other:?} where a time belongs"),
    }
}

fn number(value: Option<&Value>) -> Result<f64> {
    match value {
        Some(Value::Float(n)) => Ok(*n),
        other => bail!("the search gave {other:?} as a score"),
    }
}

fn items(value: Option<&Value>) -> Result<&[Value]> {
    match value {
        Some(Value::List(values)) => Ok(values),
        other => bail!("the database holds {other:?} where a list belongs"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::text::terms;

    fn fact_of(topic: &str, text: &str, words: &str) -> Fact {
        Fact::new(Topic::parse(topic).unwrap(), text, words).unwrap()
    }

    fn put(store: &Store, facts: Vec<Fact>) -> Saved {
        let edit = Edit {
            put: facts,
            ..Edit::default()
        };
        store.change(&|_| Ok(edit.clone())).unwrap()
    }

    fn found(store: &Store, words: &str) -> Vec<String> {
        let hits = store.search(&terms(words), 10).unwrap();
        hits.into_iter().map(|f| f.text).collect()
    }

    fn sample() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        let mut moved = fact_of("Home", "I live in Utrecht.", "address city");
        moved.replaced.push(Past {
            text: "I live in Leeds.".into(),
            until: None,
        });
        let facts = vec![
            fact_of(
                "Car > Oil",
                "I change the oil every 10 000 km.",
                "engine service",
            ),
            moved,
            fact_of("Здоровье/Сон", "Ложусь спать в 23:00.", "sleep bedtime"),
        ];
        assert_eq!(put(&store, facts), Saved::default());
        (dir, store)
    }

    #[test]
    fn scoped_topic_rows_keep_hierarchy_history_and_sort_order() {
        let (dir, store) = sample();
        put(
            &store,
            vec![
                fact_of("Carpet", "A different topic.", ""),
                fact_of("Home/Garden", "The garden is green.", ""),
                fact_of("Café > Menu", "Cafe menu.", ""),
            ],
        );
        let topics = [
            "car",
            "HOME",
            "здоровье",
            "Home/Garden",
            "CAFE\u{301}",
            "missing",
        ]
        .map(|t| Topic::parse(t).unwrap());
        let all = store.all().unwrap();
        let expected = all
            .into_iter()
            .filter(|f| topics.iter().any(|t| f.topic.is_in(t)))
            .map(Row::from)
            .collect::<Vec<_>>();
        let before = fs::read(Store::file(dir.path())).unwrap();
        assert_eq!(store.topic_rows(&topics).unwrap(), expected);
        assert!(
            store
                .topic_rows(&[Topic::parse("missing").unwrap()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(Store::file(dir.path())).unwrap(), before);
    }

    #[test]
    fn scoped_things_keep_canonical_names_links_text_mentions_and_exact_omission() {
        let (dir, store) = sample();
        let mut gym = tagged(
            &store,
            "Gym is paid from Nordbank.",
            "Agreement: Gym; Account: Nordbank",
            "Gym PAID_FROM Nordbank",
        );
        gym.replaced.push(Past {
            text: "Gym was paid in cash.".into(),
            until: Some(Moment(1)),
        });
        let mut facts = vec![
            gym,
            tagged(&store, "I write it daily.", "Service: Go", ""),
            fact_of("A", "Go is fast.", ""),
            fact_of("B", "I go home.", ""),
            fact_of("Archive", "Nordbank’s card was blue.", ""),
            fact_of("Misc", "The unknown thing oil is here.", ""),
        ];
        facts.extend((0..53).map(|n| {
            tagged(
                &store,
                &format!("Nordbank transaction {n}."),
                "Account: Nordbank",
                "",
            )
        }));
        put(&store, facts);
        let before = fs::read(Store::file(dir.path())).unwrap();
        let all = store.all().unwrap();
        let known = Things::of(&all);
        let expected_names = known.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            store
                .known_things()
                .unwrap()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            expected_names
        );
        for names in [
            vec!["nordbank", "Agreement: Gym"],
            vec!["go", "oil", "Nordbnk"],
            vec!["nordbank", "nordbank"],
        ] {
            let names = names.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let canonical: Vec<_> = names
                .iter()
                .map(|raw| {
                    let (_, name) = graph::split(raw);
                    known.get(name).map_or(name, |t| t.name.as_str())
                })
                .collect();
            let keys: Vec<_> = canonical.iter().map(|n| graph::key(n)).collect();
            let (mut expected, rest): (Vec<_>, Vec<_>) = all
                .clone()
                .into_iter()
                .partition(|f| f.about.iter().any(|t| keys.contains(&t.key())));
            expected.extend(
                rest.into_iter()
                    .filter(|f| canonical.iter().any(|n| graph::is_named_in(n, &f.text))),
            );
            let scope = store.thing_scope(&names, 50).unwrap();
            assert_eq!(scope.total, expected.len());
            assert_eq!(
                scope.facts,
                expected
                    .into_iter()
                    .take(50)
                    .map(Row::from)
                    .collect::<Vec<_>>()
            );
            let expected_links: std::collections::BTreeSet<_> = all
                .iter()
                .flat_map(|f| &f.links)
                .filter(|l| keys.iter().any(|k| l.touches(k)))
                .map(ToString::to_string)
                .collect();
            assert_eq!(
                scope
                    .links
                    .iter()
                    .map(ToString::to_string)
                    .collect::<std::collections::BTreeSet<_>>(),
                expected_links
            );
        }
        assert_eq!(fs::read(Store::file(dir.path())).unwrap(), before);
    }

    #[test]
    fn scoped_reads_and_bundle_view_hold_the_same_snapshot_across_a_replacement() {
        let (dir, store) = sample();
        let old = tagged(&store, "Old Northbank fact.", "Account: Northbank", "");
        put(&store, vec![old]);
        let topics = [Topic::parse("Money").unwrap()];
        let names = ["Northbank".to_string()];
        let prior_rows = store.topic_rows(&topics).unwrap();
        let prior_scope = store.thing_scope(&names, 50).unwrap().facts;
        let bytes = fs::read(Store::file(dir.path())).unwrap();
        let bundle = Database::open_bundle_bytes(&bytes, OpenOptions::default()).unwrap();
        assert!(bundle.is_read_only());
        let mut reader = bundle.connect().unwrap();
        let new = tagged(&store, "New Northbank fact.", "Account: Northbank", "");
        store
            .read(|db| {
                assert_eq!(topic_rows(db, &topics)?, prior_rows);
                put(&store, vec![new.clone()]);
                assert_eq!(topic_rows(db, &topics)?, prior_rows);
                assert_eq!(thing_scope(db, &names, 50)?.facts, prior_scope);
                Ok(())
            })
            .unwrap();
        assert_eq!(topic_rows(&mut reader, &topics).unwrap(), prior_rows);
        assert_eq!(
            thing_scope(&mut reader, &names, 50).unwrap().facts,
            prior_scope
        );
        assert!(reader.query("CREATE (:Fact)").is_err());
        assert_eq!(
            store.topic_rows(&topics).unwrap().len(),
            prior_rows.len() + 1
        );
        assert_eq!(
            store.thing_scope(&names, 50).unwrap().facts.len(),
            prior_scope.len() + 1
        );
    }

    #[test]
    fn indexed_lookup_matches_the_full_scan_and_lexical_search() {
        use crate::domain::text::fingerprint;
        let (dir, store) = sample();
        let mut gym = tagged(
            &store,
            "Gym costs 40 euros from Nordbank.",
            "Agreement: Gym; Account: Nordbank",
            "Gym PAID_FROM Nordbank",
        );
        gym.replaced.push(Past {
            text: "Gym costs 20 euros.".into(),
            until: Some(Moment(1)),
        });
        gym.replaced.push(Past {
            text: "Gym costs 30 euros.".into(),
            until: None,
        });
        let rent = tagged(
            &store,
            "Rent is paid from Nordbank.",
            "Agreement: Rent; Account: Nordbank",
            "Rent PAID_FROM Nordbank",
        );
        let free = fact_of("Inbox", "No metadata.", "");
        put(&store, vec![gym, rent, free]);
        let file = Store::file(dir.path());
        let before = fs::read(&file).unwrap();
        let all = store.all().unwrap();
        for fact in all {
            let query = fact.text.to_uppercase();
            let print = fingerprint(&query).unwrap();
            assert_eq!(
                store.lookup(&print, &terms(&query), 5).unwrap(),
                Lookup::Known(fact)
            );
        }
        for query in [
            "Gym costs 20 euros.",
            "rent account",
            "nonexistent",
            "Ложусь спать",
        ] {
            let print = fingerprint(query).unwrap();
            let query_terms = terms(query);
            assert_eq!(
                store.lookup(&print, &query_terms, 5).unwrap(),
                Lookup::Similar(store.search(&query_terms, 5).unwrap())
            );
        }
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    #[test]
    fn one_read_remains_consistent_across_snapshot_publication() {
        let (_dir, store) = sample();
        let replacement = fact_of("Home", "I live in Porto.", "address city");
        let print = replacement.fingerprint();
        let query = terms(&replacement.text);
        let prior = store.search(&query, 5).unwrap();
        store
            .read(|db| {
                assert!(exact(db, &print)?.is_none());
                // An ordinary writer publishes a fresh snapshot between the two
                // queries. The read connection remains on the earlier file.
                put(&store, vec![replacement.clone()]);
                assert_eq!(search(db, &query, 5)?, prior);
                assert!(exact(db, &print)?.is_none());
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(store.lookup(&print, &query, 5).unwrap(), Lookup::Known(f) if f.text == replacement.text)
        );
    }

    #[test]
    fn facts_come_back_as_they_were_stored() {
        let (dir, store) = sample();
        let all = store.all().unwrap();
        let topics: Vec<&str> = all.iter().map(|f| f.topic.as_str()).collect();
        assert_eq!(topics, ["Car > Oil", "Home", "Здоровье/Сон"]);
        assert_eq!(all[0].words, "engine service");
        assert!(all.iter().all(|f| f.added.is_some()));
        assert_eq!(all[1].replaced[0].text, "I live in Leeds.");
        assert!(all[1].replaced[0].until.is_some());
        // Another process sees the same.
        let other = Store::new(dir.path()).unwrap();
        assert_eq!(other.all().unwrap(), all);
        assert!(dir.path().join("Здоровье/Сон.md").exists(), "the copy");
        assert!(Store::file(dir.path()).exists());
        assert!(!dir.path().join(".chaos-kb/new.rl").exists());
    }

    /// `text` about `about`, with `links`, as the facts in `store` know them.
    fn tagged(store: &Store, text: &str, about: &str, links: &str) -> Fact {
        let things = Things::of(&store.all().unwrap());
        let read = things.read(&[about.to_string()], &[links.to_string()]);
        let (about, links) = read.unwrap();
        let mut fact = fact_of("Money", text, "");
        fact.tag(about, links);
        fact
    }

    #[test]
    fn things_and_links_are_a_typed_graph() {
        let (dir, store) = sample();
        let gym = tagged(
            &store,
            "The gym is paid from Nordbank.",
            "Agreement: Gym; Account: Nordbank",
            "Gym PAID_FROM Nordbank",
        );
        put(&store, vec![gym.clone()]);
        let rent = tagged(
            &store,
            "Rent is paid from Nordbank too.",
            "Agreement: Rent; nordbank",
            "Rent PAID_FROM Nordbank",
        );
        put(&store, vec![rent.clone()]);
        let all = store.all().unwrap();
        for (found, put) in all[2..].iter().zip([gym, rent]) {
            assert_eq!((&found.text, &found.about), (&put.text, &put.about));
            assert_eq!(found.links, put.links);
        }
        // Any Cypher client can follow the links.
        let paid = store.read(|db| {
            let query = "MATCH (a:Agreement)-[l:PAID_FROM]->(:Account {key: 'nordbank'}) \
                 MATCH (f:Fact {print: l.fact}) RETURN a.name, f.text ORDER BY a.name";
            Ok(db.query(query)?.rows)
        });
        let row = |name, fact| vec![text(name), text(fact)];
        assert_eq!(
            paid.unwrap().unwrap(),
            [
                row("Gym", "The gym is paid from Nordbank."),
                row("Rent", "Rent is paid from Nordbank too."),
            ]
        );
        // They go with the last fact that names them.
        let edit = Edit {
            remove: vec![all[2].fingerprint()],
            ..Edit::default()
        };
        store.change(&|_| Ok(edit.clone())).unwrap();
        let things = Things::of(&store.all().unwrap());
        let names: Vec<&str> = things.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["Nordbank", "Rent"]);
        let file = fs::read(Store::file(dir.path())).unwrap();
        assert!(!file.windows(3).any(|w| w == b"Gym"));
    }

    #[test]
    fn a_change_that_breaks_the_ontology_is_refused() {
        let (dir, store) = sample();
        let gym = tagged(
            &store,
            "Gym.",
            "Agreement: Gym; Account: A",
            "Gym PAID_FROM A",
        );
        put(&store, vec![gym]);
        let file = fs::read(Store::file(dir.path())).unwrap();
        let other = tagged(&store, "New.", "gym; Account: B", "Gym PAID_FROM B");
        let edit = Edit {
            put: vec![other],
            ..Edit::default()
        };
        let e = store.change(&|_| Ok(edit.clone())).unwrap_err();
        assert!(e.to_string().contains("only one PAID_FROM"), "{e}");
        assert_eq!(fs::read(Store::file(dir.path())).unwrap(), file);
    }

    #[test]
    fn search_finds_text_topic_words_and_other_word_forms() {
        let (_dir, store) = sample();
        let oil = "I change the oil every 10 000 km.";
        for words in [
            "oil",
            "changing",
            "CAR",
            "engines",
            "serv*",
            "zebra service",
        ] {
            assert_eq!(found(&store, words), [oil], "{words}");
        }
        assert_eq!(found(&store, "спать"), ["Ложусь спать в 23:00."]);
        assert_eq!(found(&store, "bedtimes"), ["Ложусь спать в 23:00."]);
        assert!(found(&store, "zebra").is_empty());
        for syntax in [
            "(", "oil AND", "\"oil", "oil^", "oil~2 -", "text:oil", "OR", "*",
        ] {
            let hits = store.search(&terms(syntax), 10);
            assert!(hits.is_ok(), "{syntax}: {hits:?}");
        }
        assert_eq!(
            store.search(&terms("oil sleep address"), 2).unwrap().len(),
            2
        );
        assert!(store.search(&terms("oil"), 0).unwrap().is_empty());
    }

    #[test]
    fn an_earlier_version_leads_to_the_current_fact() {
        let (_dir, store) = sample();
        put(
            &store,
            vec![fact_of("Travel", "Trains to Leeds are slow.", "")],
        );
        let hits = store.search(&terms("leeds"), 10).unwrap();
        assert_eq!(hits.len(), 2);
        let home = hits.iter().find(|f| f.text == "I live in Utrecht.");
        assert_eq!(home.unwrap().replaced, ["I live in Leeds."]);
        // Found by both its versions, a fact is listed once.
        assert_eq!(found(&store, "live"), ["I live in Utrecht."]);
    }

    #[test]
    fn a_facts_history_does_not_hide_other_matching_facts() {
        let (_dir, store) = sample();
        let mut osprey = fact_of(
            "Osprey > Accounting",
            "Osprey files finalized statements each month.",
            "filing schedule",
        );
        let earlier: Vec<String> = (1..=90).map(|n| format!("Ledger statement {n}.")).collect();
        osprey.replaced = earlier
            .iter()
            .map(|text| Past {
                text: text.clone(),
                until: None,
            })
            .collect();
        let wren = fact_of(
            "Wren > Reports",
            "Wren publishes the observation ledger quarterly.",
            "publication records bird survey",
        );
        put(&store, vec![osprey, wren]);

        let hits = store.search(&terms("ledger"), 20).unwrap();
        let texts: Vec<_> = hits.iter().map(|hit| hit.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Osprey files finalized statements each month.",
                "Wren publishes the observation ledger quarterly.",
            ]
        );
        assert_eq!(hits[0].replaced, earlier);
        assert!(hits[1].replaced.is_empty());
        assert_eq!(store.search(&terms("ledger"), 1).unwrap(), hits[..1]);
    }

    #[test]
    fn a_change_takes_facts_out_and_puts_facts_in() {
        let (dir, store) = sample();
        let before = store.all().unwrap();
        store
            .change(&|facts| {
                assert_eq!(facts, before);
                let home = &facts[1];
                let mut new = home.clone();
                new.text = "I live in Porto.".into();
                new.added = None;
                new.replaced.push(Past {
                    text: home.text.clone(),
                    until: None,
                });
                Ok(Edit {
                    remove: vec![home.fingerprint(), facts[2].fingerprint()],
                    put: vec![new],
                })
            })
            .unwrap();
        let all = store.all().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], before[0], "the others keep everything");
        let past: Vec<&str> = all[1].replaced.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(past, ["I live in Leeds.", "I live in Utrecht."]);
        assert_eq!(all[1].replaced[0], before[1].replaced[0]);
        assert!(found(&store, "спать").is_empty(), "gone from the index");
        assert_eq!(found(&store, "utrecht"), ["I live in Porto."]);
        assert!(!dir.path().join("Здоровье").exists(), "and from the copy");
    }

    #[test]
    fn nothing_of_a_removed_fact_stays_in_any_file() {
        let (dir, store) = sample();
        // Enough facts that the database has pages of its own to leave behind.
        let many = (0..400).map(|n| fact_of("Numbers", &format!("The number is {n}."), "count"));
        put(&store, many.collect());
        let holds = |name: &str, text: &str| {
            let file = fs::read(dir.path().join(name)).unwrap();
            file.windows(text.len()).any(|w| w == text.as_bytes())
        };
        assert!(holds(".chaos-kb/facts.rl", "engine service"), "readable");
        let gone = store.all().unwrap()[0].clone();
        let edit = Edit {
            remove: vec![gone.fingerprint()],
            ..Edit::default()
        };
        store.change(&|_| Ok(edit.clone())).unwrap();
        for text in [&gone.text, &gone.words, &gone.fingerprint()] {
            assert!(!holds(".chaos-kb/facts.rl", text), "{text}");
        }
        assert!(holds(".chaos-kb/facts.rl", "I live in Leeds."));
        assert!(!dir.path().join("Car.md").exists());
    }

    #[test]
    fn a_refused_or_failed_change_changes_nothing() {
        let (dir, store) = sample();
        let before = store.all().unwrap();
        let file = fs::read(Store::file(dir.path())).unwrap();
        let refused = store.change(&|_| bail!("no"));
        assert_eq!(refused.unwrap_err().to_string(), "no");
        assert_eq!(
            store.change(&|_| Ok(Edit::default())).unwrap(),
            Saved::default()
        );
        // The database itself keeps a text from being stored twice.
        let twice = store.change(&|facts| {
            Ok(Edit {
                put: vec![facts[0].clone()],
                ..Edit::default()
            })
        });
        let e = format!("{:#}", twice.unwrap_err());
        assert!(e.starts_with("nothing was changed"), "{e}");
        assert_eq!(fs::read(Store::file(dir.path())).unwrap(), file);
        assert_eq!(store.all().unwrap(), before);
        // What the failed change left behind does not disturb the next one.
        put(&store, vec![fact_of("Car", "Blue.", "")]);
        assert_eq!(store.all().unwrap().len(), 4);
    }

    #[test]
    fn a_copy_that_cannot_be_written_is_a_warning() {
        let (dir, store) = sample();
        fs::write(dir.path().join("Boat.md"), "My own note.\n").unwrap();
        let saved = put(&store, vec![fact_of("Boat", "Blue.", "")]);
        let warning = saved.warning.unwrap();
        assert!(
            warning.contains("is stored") && warning.contains("Boat.md"),
            "{warning}"
        );
        assert_eq!(found(&store, "blue"), ["Blue."]);
    }

    #[test]
    fn a_new_folder_is_empty_and_a_lost_database_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path()).unwrap();
        assert!(store.all().unwrap().is_empty());
        assert!(found(&store, "oil").is_empty());
        assert!(
            !dir.path().join(".chaos-kb").exists(),
            "reading makes nothing"
        );
        assert!(Store::new(&dir.path().join("nowhere")).is_err());

        let (dir, store) = sample();
        fs::remove_file(Store::file(dir.path())).unwrap();
        for e in [
            store.all().unwrap_err(),
            store.change(&|_| panic!("must not decide")).unwrap_err(),
        ] {
            assert!(e.to_string().contains("chaos-kb import"), "{e}");
        }
        assert!(dir.path().join("Home.md").exists(), "the copy is untouched");
        let restoring = Store::new(dir.path()).unwrap().restoring();
        assert!(restoring.all().unwrap().is_empty());
    }

    #[test]
    fn the_notes_of_version_2_are_no_empty_knowledge_base() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Tea.md"), "- Tea, not coffee.\n").unwrap();
        fs::create_dir(dir.path().join(".chaos-kb")).unwrap();
        fs::write(dir.path().join(".chaos-kb/index.redb"), "").unwrap();
        let open = || Store::new(dir.path()).unwrap();
        for e in [
            open().all().unwrap_err(),
            open().search(&["tea".into()], 20).unwrap_err(),
            open().change(&|_| panic!("must not decide")).unwrap_err(),
            open().restoring().all().unwrap_err(),
        ] {
            assert!(e.to_string().contains("into a new folder"), "{e}");
        }
        assert!(!Store::file(dir.path()).exists());
    }

    #[test]
    fn a_read_disturbed_by_a_change_is_made_again() {
        let (dir, store) = sample();
        let tries = std::cell::Cell::new(0);
        let count = store.read(|db| {
            tries.set(tries.get() + 1);
            if tries.get() == 1 {
                put(&Store::new(dir.path())?, vec![fact_of("Car", "Blue.", "")]);
                bail!("the file was swapped");
            }
            Ok(all(db)?.len())
        });
        assert_eq!((count.unwrap(), tries.get()), (Some(4), 2));
        // An error that no change explains is an error.
        let broken = store.read(|_| -> Result<()> { bail!("broken") });
        assert_eq!(broken.unwrap_err().to_string(), "broken");
    }

    #[test]
    fn writers_wait_for_each_other_and_readers_never_wait() {
        let (dir, store) = sample();
        let path = dir.path();
        std::thread::scope(|scope| {
            for writer in 0..4 {
                scope.spawn(move || {
                    let store = Store::new(path).unwrap();
                    for n in 0..5 {
                        let text = format!("Number {writer} {n}.");
                        put(&store, vec![fact_of("Numbers", &text, "count")]);
                    }
                });
            }
            for _ in 0..2 {
                scope.spawn(move || {
                    let store = Store::new(path).unwrap();
                    for _ in 0..40 {
                        assert!(store.all().unwrap().len() >= 3);
                        assert_eq!(found(&store, "utrecht").len(), 1);
                    }
                });
            }
        });
        assert_eq!(store.all().unwrap().len(), 23);
    }
}
