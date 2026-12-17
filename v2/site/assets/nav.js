/* Reading order and chapter cards. Checked against sources.toml by tests/site.rs. */
window.TUTORIAL = {
  chapters: [
    { id: "start", kanji: "始", name: "Start here", blurb: "Create an isolated example and decide what belongs in it." },
    { id: "answer", kanji: "答", name: "Find and correct", blurb: "Look up a fact, follow its links and revise it safely." },
    { id: "store", kanji: "蔵", name: "Storage", blurb: "Understand the original, its copy and the limits of import." },
    { id: "agents", kanji: "繋", name: "Clients", blurb: "Connect a local browser or an agent to the same data." }
  ],
  pages: [
    { slug: "chaos-kb", chapter: "start", title: "First run", blurb: "Install the Rust binary and store one fact in a temporary folder." },
    { slug: "capture", chapter: "start", title: "Keep one useful fact", blurb: "Separate a durable rule from a mixed message before calling remember." },
    { slug: "search", chapter: "answer", title: "Search and check", blurb: "Use search for a question and check for a known sentence." },
    { slug: "topics", chapter: "answer", title: "Topics and read", blurb: "Inspect an entire branch and find gaps in the metadata." },
    { slug: "ontology", chapter: "answer", title: "Things, links and rules", blurb: "Trace a payment from an agreement to an account and test an invalid link." },
    { slug: "corrections", chapter: "answer", title: "Corrections and removal", blurb: "Replace an outdated claim without losing its previous wording." },
    { slug: "storage", chapter: "store", title: "Database and backup", blurb: "Back up the original file and verify a separate restore." },
    { slug: "import", chapter: "store", title: "Import reviewed notes", blurb: "Try a one-time import without touching the working database." },
    { slug: "dashboard", chapter: "agents", title: "Local dashboard", blurb: "Inspect a fact, search and edit on the same machine." },
    { slug: "mcp", chapter: "agents", title: "Agents and MCP", blurb: "Give an agent access to one folder or a named set of folders." }
  ]
};

/* site.js draws the rail with the Tengu mark; give it chaos-kb's own. Deferred
   scripts run before DOMContentLoaded, so the rail exists by then. */
document.addEventListener("DOMContentLoaded", function () {
  var set = function (sel, text) {
    Array.prototype.forEach.call(document.querySelectorAll(sel), function (e) { e.textContent = text; });
  };
  set(".brand-mark", "知");
  set(".brand-name", "chaos-kb");
  set(".brand-sub", "Field manual");
});
