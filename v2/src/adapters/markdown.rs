//! Markdown: the copy of the facts that is written after every change, and
//! the reader `import` uses. What the writer writes, the reader reads back.
//!
//! The copy has one page per topic, `Health/Sleep.md`, with the topic's
//! sections as headings and one list item per fact. A fact's search words, its
//! things and its links stand below it in comments.

use crate::domain::fact::Fact;
use crate::domain::graph::{NEXT, Things};
use crate::domain::topic::Topic;
use anyhow::{Context, Result, bail};
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The first line of every page of the copy. Only files that start with it
/// are ever rewritten or deleted.
const MARK: &str =
    "<!-- Written by chaos-kb from its database. Changes made here are overwritten. -->";

/// What starts the comments below a fact: its search words, the things it is
/// about and the links it states.
const NOTES: [&str; 3] = ["<!-- words: ", "<!-- about: ", "<!-- links: "];
const NOTES_END: &str = " -->";

/// The Markdown dialect: Obsidian's tables, tasks, front matter and wikilinks.
const DIALECT: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS)
    .union(Options::ENABLE_WIKILINKS);

/// The copy in the folder `root`.
pub struct MarkdownCopy {
    root: PathBuf,
}

impl MarkdownCopy {
    pub fn new(root: &Path) -> MarkdownCopy {
        MarkdownCopy {
            root: root.to_path_buf(),
        }
    }

    /// Whether the folder holds pages of a copy.
    pub fn exists(&self) -> Result<bool> {
        Ok(self.pages()?.next().is_some())
    }

    /// Make the pages equal to `facts` (sorted by topic): write the ones that
    /// differ, delete the ones without facts. A file chaos-kb did not write
    /// is never touched; when a page needs its place, the error names it.
    pub fn write(&self, facts: &[Fact]) -> Result<()> {
        // Pages that differ only in case are one file on many disks.
        let mut pages: BTreeMap<String, Vec<&Fact>> = BTreeMap::new();
        for fact in facts {
            let page = fact.topic.page().to_lowercase();
            pages.entry(page).or_default().push(fact);
        }
        let mut existing: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for path in self.pages()? {
            let key = topic_path(&self.root, &path).to_lowercase();
            existing.entry(key).or_default().push(path);
        }
        let mut gone = Vec::new();
        let mut foreign = Vec::new();
        for (key, facts) in &pages {
            let name = format!("{}.md", facts[0].topic.page());
            let requested = self.root.join(&name);
            let mut copies = existing.remove(key).unwrap_or_default();
            // Reuse a generated path when only its spelling changed. Prefer
            // the requested path if an earlier write already created it.
            let path = if copies.is_empty() {
                requested
            } else {
                let keep = copies.iter().position(|path| *path == requested);
                copies.remove(keep.unwrap_or(0))
            };
            let wanted = page(facts);
            match fs::read_to_string(&path) {
                Ok(text) if text == wanted => {}
                Ok(text) if !text.starts_with(MARK) => {
                    foreign.push(name);
                    continue;
                }
                _ => write(&path, &wanted).with_context(|| format!("writing {name}"))?,
            }
            gone.extend(copies);
        }
        gone.extend(existing.into_values().flatten());
        for path in gone {
            fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
            // Its folder goes too when that was its last page.
            let mut folder = path.parent();
            while let Some(dir) = folder.filter(|d| *d != self.root && fs::remove_dir(d).is_ok()) {
                folder = dir.parent();
            }
        }
        if !foreign.is_empty() {
            bail!(
                "not copied, because a file chaos-kb did not write is in the way: {}",
                foreign.join(", ")
            );
        }
        Ok(())
    }

    /// The files of the copy.
    fn pages(&self) -> Result<impl Iterator<Item = PathBuf>> {
        Ok(files(&self.root)?.into_iter().filter(|path| {
            let mut start = vec![0; MARK.len()];
            let file = fs::File::open(path);
            file.and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == MARK.as_bytes()
        }))
    }
}

/// Every fact in the Markdown files of `folder`, with the files left out
/// because their path cannot be a topic. A top-level list item, paragraph,
/// table, quote or code block is one fact. An ordered list is one fact, and so
/// is a paragraph that ends with `:` together with the list after it, because
/// their parts say little alone.
pub fn read(folder: &Path) -> Result<(Vec<Fact>, Vec<String>)> {
    let folder = fs::canonicalize(folder)
        .with_context(|| format!("folder {} not found", folder.display()))?;
    let (mut facts, mut skipped) = (Vec::new(), Vec::new());
    for path in files(&folder)? {
        let name = topic_path(&folder, &path);
        if Topic::new(&name, &[]).is_err() {
            skipped.push(format!("{name}.md"));
            continue;
        }
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let found = facts_of(&name, &String::from_utf8_lossy(&bytes));
        facts.extend(found.with_context(|| format!("reading {}", path.display()))?);
    }
    Ok((facts, skipped))
}

/// The Markdown files below `folder`, sorted; hidden files and folders and
/// links are passed over.
fn files(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
            let entry = entry?;
            let (path, kind) = (entry.path(), entry.file_type()?);
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() && path.extension().is_some_and(|e| e == "md") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The topic page a file stands for: its path in `root` without `.md`.
fn topic_path(root: &Path, path: &Path) -> String {
    let inside = path.strip_prefix(root).unwrap_or(path).with_extension("");
    let parts: Vec<String> = inside
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let name = parts.join("/");
    Topic::new(&name, &[]).map_or(name, |topic| topic.as_str().to_string())
}

/// Write through a temporary file and a rename, so a page is never half
/// written.
fn write(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().context("a page has a folder")?;
    fs::create_dir_all(folder)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let new = folder.join(format!(".{name}.new"));
    fs::write(&new, text)?;
    Ok(fs::rename(&new, path)?)
}

/// One page: the facts of one topic, in the order given.
fn page(facts: &[&Fact]) -> String {
    let mut out = format!("{MARK}\n\n# {}\n", escape(facts[0].topic.title()));
    let mut above: Vec<&str> = Vec::new();
    let mut in_list = false;
    for fact in facts {
        let sections: Vec<&str> = fact.topic.sections().collect();
        if sections != above {
            let shared = above.iter().zip(&sections).take_while(|(a, b)| a == b);
            for (at, section) in sections.iter().enumerate().skip(shared.count()) {
                let level = "#".repeat(at + 2);
                out.push_str(&format!("\n{level} {}\n", escape(section)));
            }
            above = sections;
            in_list = false;
        }
        if !in_list {
            out.push('\n');
            in_list = true;
        }
        let mut item = fact.text.clone();
        let notes = [fact.words.clone(), list(&fact.about), list(&fact.links)];
        for (start, note) in NOTES.iter().zip(notes) {
            if !note.is_empty() {
                item.push_str(&format!("\n{start}{note}{NOTES_END}"));
            }
        }
        for (n, line) in item.lines().enumerate() {
            let margin = match (n, line) {
                // After `- `, a line of dashes would be a rule, not an item.
                (0, _) if line.chars().all(|c| c == '-' || c == ' ') => "* ",
                (0, _) => "- ",
                (_, "") => "",
                _ => "  ",
            };
            out.push_str(&format!("{margin}{line}\n"));
        }
    }
    out
}

/// `items` on one line.
fn list(items: &[impl ToString]) -> String {
    let items: Vec<String> = items.iter().map(ToString::to_string).collect();
    items.join(&format!("{NEXT} "))
}

/// `title` with every character that could be Markdown written as itself.
fn escape(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if "\\`*_[]<>#&~|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The facts of one Markdown page.
fn facts_of(name: &str, source: &str) -> Result<Vec<Fact>> {
    let title = Topic::new(name, &[])?.title().to_string();
    let mut facts: Vec<Fact> = Vec::new();
    // The headings above, each with its level.
    let mut above: Vec<(usize, String)> = Vec::new();
    // Where a paragraph ending with `:` starts, right after it.
    let mut intro: Option<usize> = None;
    let mut events = Parser::new_ext(source, DIALECT).into_offset_iter();
    while let Some((event, range)) = events.next() {
        let Event::Start(tag) = event else { continue };
        if matches!(tag, Tag::List(None)) && intro.is_none() {
            continue; // its items follow
        }
        let inside = until_end(&mut events);
        if let Tag::Heading { level, .. } = tag {
            let level = level as usize;
            above.retain(|(upper, _)| *upper < level);
            above.push((level, inside));
            intro = None;
            continue;
        }
        let whole = match (&tag, intro.take()) {
            (Tag::List(_), Some(start)) => {
                facts.pop();
                start..range.end
            }
            _ => range,
        };
        let text = source[whole.clone()].trim_end();
        if matches!(tag, Tag::Paragraph) && text.ends_with(':') {
            intro = Some(whole.start);
        }
        let (text, [words, about, links]) = match tag {
            Tag::HtmlBlock if text.trim_start().starts_with("<!--") => continue,
            Tag::MetadataBlock(_) => (text.trim_matches('-').to_string(), Default::default()),
            Tag::Item => item(source, &whole),
            _ => (text.to_string(), Default::default()),
        };
        let mut sections: Vec<&str> = above.iter().map(|(_, text)| text.as_str()).collect();
        if sections.first() == Some(&title.as_str()) {
            sections.remove(0);
        }
        sections.truncate(5);
        let topic = Topic::new(name, &sections).or_else(|_| Topic::new(name, &[]))?;
        // A text without letters or digits (a rule, an empty item) is no fact.
        let Ok(mut fact) = Fact::new(topic, &text, &words) else {
            continue;
        };
        let (about, links) = Things::default().read(&[about], &[links])?;
        fact.tag(about, links);
        facts.push(fact);
    }
    Ok(facts)
}

/// Pass over everything up to the end of the block just begun, and give back
/// its plain text.
fn until_end<'s>(events: &mut impl Iterator<Item = (Event<'s>, Range<usize>)>) -> String {
    let (mut depth, mut text) = (1, String::new());
    for (event, _) in events {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            Event::Text(t) | Event::Code(t) => text.push_str(&t),
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            _ => {}
        }
        if depth == 0 {
            break;
        }
    }
    text.trim().to_string()
}

/// A list item without its bullet and margin, and the [`NOTES`] below it.
fn item(source: &str, range: &Range<usize>) -> (String, [String; 3]) {
    let raw = source[range.clone()].trim_end();
    let body = raw.get(1..).unwrap_or_default();
    let spaces = body.len() - body.trim_start_matches(' ').len();
    let line_start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let margin = range.start - line_start + 1 + spaces.clamp(1, 4);
    let lines = body.trim_start_matches(' ').lines().enumerate();
    let mut lines: Vec<&str> = lines
        .map(|(n, line)| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if n == 0 {
                line
            } else {
                &line[spaces.min(margin)..]
            }
        })
        .collect();
    let mut notes: [String; 3] = Default::default();
    // Written last, so read first. Only the last lines are notes: a fact may
    // end with a line that looks like one.
    for (start, note) in NOTES.iter().zip(&mut notes).rev() {
        let last = lines.last().and_then(|l| l.strip_prefix(start));
        if let Some(found) = last.and_then(|l| l.strip_suffix(NOTES_END)) {
            *note = found.to_string();
            lines.pop();
        }
    }
    (lines.join("\n"), notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(topic: &str, text: &str, words: &str) -> Fact {
        Fact::new(Topic::parse(topic).unwrap(), text, words).unwrap()
    }

    /// `(topic, text, words with things and links)` of every fact.
    fn rows(facts: &[Fact]) -> Vec<(String, String, String)> {
        let notes = |f: &Fact| format!("{} | {} | {}", f.words, list(&f.about), list(&f.links));
        let row = |f: &Fact| (f.topic.to_string(), f.text.clone(), notes(f));
        facts.iter().map(row).collect()
    }

    fn tag(fact: &mut Fact, about: &str, links: &str) {
        let read = Things::default().read(&[about.into()], &[links.into()]);
        let (about, links) = read.unwrap();
        fact.tag(about, links);
    }

    fn tree(root: &Path) -> Vec<String> {
        let found = files(root).unwrap();
        found.iter().map(|p| topic_path(root, p)).collect()
    }

    #[test]
    fn a_page_is_plain_markdown() {
        let mut facts = [
            fact("Work/Car", "Winter tyres go on in November.", ""),
            fact(
                "Work/Car > Oil",
                "Every 10 000 km.\n\nUse 5W-30.",
                "engine service",
            ),
            fact("Work/Car > Oil > Filter", "Changed each time.", ""),
        ];
        let links = "Car USES 5W-30; Car OWNS Filter";
        assert!(Things::default().read(&[], &[links.into()]).is_err());
        let links = "Car USES 5W-30; Filter PART_OF Car";
        tag(
            &mut facts[1],
            "Object: Car; Object: 5W-30; Object: Filter",
            links,
        );
        tag(&mut facts[2], "Object: Filter", "");
        let text = page(&facts.iter().collect::<Vec<_>>());
        assert_eq!(
            text,
            format!(
                "{MARK}\n\n# Car\n\n- Winter tyres go on in November.\n\n## Oil\n\n\
                 - Every 10 000 km.\n\n  Use 5W-30.\n  <!-- words: engine service -->\n  \
                 <!-- about: Object: 5W-30; Object: Car; Object: Filter -->\n  \
                 <!-- links: Car USES 5W-30; Filter PART_OF Car -->\n\n\
                 ### Filter\n\n- Changed each time.\n  <!-- about: Object: Filter -->\n"
            )
        );
    }

    #[test]
    fn the_reader_reads_back_what_the_writer_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let awkward = [
            "- a list\n- in a fact",
            "# A heading",
            "```rust\nlet x = 1;\n\n    indented\n```",
            "```\nnever closed",
            "| a | b |\n|---|---|\n| 1 | 2 |",
            "> quoted\n> twice",
            "<div>\nraw html",
            "<!-- an open comment",
            "1. first\n2. second\n   - inner",
            "one\n\ntwo\n\n    code below",
            "---\nnot: front matter\n---",
            "ends with a colon:",
            "- - -\nand text",
            "***\nand text",
            "+ plus",
            "    four spaces\n    again",
            "\ttab\n\ttab",
            "**bold**, [link](https://example.com), [[Car]] and `code`",
            "Строка на русском",
            "[ ] a task",
            "line with two spaces  \nat its end",
            "=== 5",
        ];
        let mut facts: Vec<Fact> = Vec::new();
        for (n, text) in awkward.iter().enumerate() {
            let words = if n % 2 == 0 { "some words" } else { "" };
            let mut fact = fact("Notes", text, words);
            if n % 3 == 0 {
                let links = "C++ -- 5 PART_OF Дом: 5";
                tag(&mut fact, "Concept: C++ -- 5; Place: Дом: 5", links);
            }
            facts.push(fact);
        }
        for topic in [
            "Notes > C# & <b> *stars* [x] `y` a_b_c #",
            "Notes > C# & <b> *stars* [x] `y` a_b_c # > 1. Deep",
            "Здоровье/Сон > Режим",
        ] {
            facts.push(fact(topic, &format!("Under {topic}"), "word"));
        }
        MarkdownCopy::new(dir.path()).write(&facts).unwrap();
        let (found, skipped) = read(dir.path()).unwrap();
        assert!(skipped.is_empty());
        for (found, wrote) in rows(&found).iter().zip(rows(&facts)) {
            assert_eq!(*found, wrote);
        }
        assert_eq!(found.len(), facts.len());
    }

    #[test]
    fn the_copy_follows_the_facts_and_leaves_other_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let copy = MarkdownCopy::new(root);
        assert!(!copy.exists().unwrap());
        fs::write(root.join("Mine.md"), "# Mine\n\nHands off.\n").unwrap();
        copy.write(&[fact("Car", "A.", ""), fact("Deep/Er/Page", "B.", "")])
            .unwrap();
        assert!(copy.exists().unwrap());
        assert_eq!(tree(root), ["Car", "Deep/Er/Page", "Mine"]);

        copy.write(&[fact("car", "A.", "")]).unwrap();
        assert!(!root.join("Deep").exists(), "empty folders go too");
        assert_eq!(files(root).unwrap().len(), 2);

        let e = copy
            .write(&[fact("Boat", "C.", ""), fact("Mine", "D.", "")])
            .unwrap_err();
        assert!(format!("{e:#}").contains("Mine.md"), "{e:#}");
        let kept = fs::read_to_string(root.join("Mine.md")).unwrap();
        assert_eq!(kept, "# Mine\n\nHands off.\n");
        assert!(root.join("Boat.md").exists(), "the other pages are written");
    }

    #[test]
    fn changing_page_and_directory_case_leaves_one_generated_page() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let copy = MarkdownCopy::new(root);
        copy.write(&[fact("Work/Car", "Old fact.", "")]).unwrap();
        let user_path = root.join("Work/Notes.md");
        fs::write(&user_path, "A user note.").unwrap();

        copy.write(&[fact("work/car", "Current fact.", "")])
            .unwrap();

        let generated: Vec<_> = copy.pages().unwrap().collect();
        assert_eq!(generated.len(), 1);
        assert!(
            fs::read_to_string(&generated[0])
                .unwrap()
                .contains("Current fact.")
        );
        assert_eq!(fs::read_to_string(user_path).unwrap(), "A user note.");
        assert_eq!(files(root).unwrap().len(), 2);
    }

    #[test]
    fn refresh_removes_a_stale_case_variant_when_the_filesystem_allows_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let copy = MarkdownCopy::new(root);
        copy.write(&[fact("Work/Car", "Old fact.", "")]).unwrap();
        let duplicate = root.join("work/car.md");
        if duplicate.exists() {
            return; // A case-insensitive filesystem cannot have this duplicate.
        }
        fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
        fs::copy(root.join("Work/Car.md"), &duplicate).unwrap();

        copy.write(&[fact("work/car", "Current fact.", "")])
            .unwrap();

        assert_eq!(tree(root), ["work/car"]);
        assert!(
            fs::read_to_string(duplicate)
                .unwrap()
                .contains("Current fact.")
        );
    }

    #[test]
    fn pages_that_differ_only_in_case_are_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let copy = MarkdownCopy::new(dir.path());
        copy.write(&[fact("Car", "A.", ""), fact("car > Oil", "B.", "")])
            .unwrap();
        let (found, _) = read(dir.path()).unwrap();
        let texts: Vec<&str> = found.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["A.", "B."]);
    }

    #[test]
    fn notes_written_by_hand_become_facts() {
        let source = "---\ncar: Corolla\n---\n# Car\n\nOwned since 2018.\nSecond line.\n\n\
            ## Oil\n\n* every 10 000 km\n* with a filter:\n    - brand A\n    - brand B\n\n\
            Before a trip I check:\n\n- tyres\n- lights\n\n#### Steps\n\n1. drain\n2. fill\n\n---\n\n\
            <!-- a comment -->\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n-\n";
        let rows = rows(&facts_of("My/Car", source).unwrap());
        let got: Vec<(&str, &str)> = rows
            .iter()
            .map(|(topic, text, _)| (topic.as_str(), text.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("My/Car", "car: Corolla"),
                ("My/Car", "Owned since 2018.\nSecond line."),
                ("My/Car > Oil", "every 10 000 km"),
                ("My/Car > Oil", "with a filter:\n  - brand A\n  - brand B"),
                (
                    "My/Car > Oil",
                    "Before a trip I check:\n\n- tyres\n- lights"
                ),
                ("My/Car > Oil > Steps", "1. drain\n2. fill"),
                ("My/Car > Oil > Steps", "| a | b |\n|---|---|\n| 1 | 2 |"),
            ]
        );
    }

    #[test]
    fn files_that_cannot_be_topics_are_named() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a:b.md"), "Text.\n").unwrap();
        fs::write(dir.path().join("Fine.md"), "Text.\n").unwrap();
        fs::write(dir.path().join(".hidden.md"), "Text.\n").unwrap();
        fs::write(dir.path().join("other.txt"), "Text.\n").unwrap();
        let (facts, skipped) = read(dir.path()).unwrap();
        assert_eq!(facts.len(), 1);
        assert_eq!(skipped, ["a:b.md"]);
        assert!(read(&dir.path().join("nowhere")).is_err());
        let wrong = "# Car\n\n- Blue.\n  <!-- about: Colour: Blue -->\n";
        fs::write(dir.path().join("Car.md"), wrong).unwrap();
        let e = format!("{:#}", read(dir.path()).unwrap_err());
        assert!(e.contains("Car.md") && e.contains("`Colour: Blue`"), "{e}");
    }
}
