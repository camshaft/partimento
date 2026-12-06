//! The kinds of citation that spec.toml's `[evidence]` states for each binding, which a render
//! writes into each requirement file as its `require`: a set whose requirements that bind the
//! system need an implementation and a test, and whose requirements that bind the process need
//! nothing; the same set without `[evidence]`; a set whose `[evidence]` states the kinds of one
//! binding alone; and the findings of a kind that duvet doesn't know and of a kind that a list
//! repeats.
//!
//! The tests build each tree in memory, so they read no file and run on wasm32 too.

use partimento::{ByteVec, Options, Tree};

const SPEC: &str = r#"prefix = "EX"
levels = ["MUST"]

[paths]
rfcs = "rfcs"
rendered = "rendered"
requirements = ".duvet/requirements"

[[system]]
name = "core"
first = 1
last = 99
"#;

const INDEX: &str = r#"[[rfc]]
number = 1
title = "Rules"
area = "core"
"#;

const RFC: &str = r#"number = 1
title = "Rules"
area = "core"
abstract = "The rules of the program, and how its specification changes."
retired = []
"#;

const SECTION: &str = r#"[section]
anchor = "rules"
title = "Rules"
problem = "A reader doesn't know what the program does."
motivation = "A rule says what it does."

[[requirement]]
binds_to = "system"
rationale = "The tests need this requirement."
id = "EX-0001-001"
level = "MUST"
polarity = "required"
statement = "The program MUST answer each question."

[[requirement]]
binds_to = "process"
rationale = "The tests need this requirement."
id = "EX-0001-002"
level = "MUST"
polarity = "required"
statement = "A change of a requirement MUST be reviewed."
"#;

const SYSTEM_FILE: &str = ".duvet/requirements/0001-rules/01-rules/EX-0001-001.toml";
const PROCESS_FILE: &str = ".duvet/requirements/0001-rules/01-rules/EX-0001-002.toml";

/// The set with `evidence` after its spec.toml.
fn tree(evidence: &str) -> Tree {
    let files = [
        ("spec.toml", format!("{SPEC}{evidence}")),
        ("rfcs/index.toml", INDEX.to_string()),
        ("rfcs/0001-rules/rfc.toml", RFC.to_string()),
        ("rfcs/0001-rules/01-rules.toml", SECTION.to_string()),
    ];
    let mut tree = Tree::default();
    for (path, text) in files {
        tree.files.insert(path.to_string(), ByteVec::from(text));
    }
    tree
}

fn file(tree: &Tree, path: &str) -> String {
    String::from_utf8(tree.files[path].copy_to_bytes().to_vec()).unwrap()
}

/// The requirement file of a requirement of the set's one section, with the `require` line given.
fn requirement_file(id: &str, statement: &str, require: &str) -> String {
    format!(
        "target = \"rendered/0001-rules/01-rules.md#{id}\"\n\n[[spec]]\nlevel = \"MUST\"\nquote = \"{statement}\"\n{require}"
    )
}

#[test]
fn each_requirement_file_requires_the_kinds_of_its_binding() {
    let evidence = "\n[evidence]\nsystem = [\"implementation\", \"test\"]\nprocess = []\n";
    let rendered = partimento::render(&tree(evidence)).unwrap();
    let system = requirement_file(
        "EX-0001-001",
        "The program MUST answer each question.",
        "require = [\"implementation\", \"test\"]\n",
    );
    let process = requirement_file(
        "EX-0001-002",
        "A change of a requirement MUST be reviewed.",
        "require = []\n",
    );
    assert_eq!(file(&rendered, SYSTEM_FILE), system);
    assert_eq!(file(&rendered, PROCESS_FILE), process);
}

#[test]
fn a_set_without_evidence_writes_no_require() {
    let rendered = partimento::render(&tree("")).unwrap();
    let system = requirement_file("EX-0001-001", "The program MUST answer each question.", "");
    assert_eq!(file(&rendered, SYSTEM_FILE), system);
}

#[test]
fn a_binding_whose_kinds_are_not_stated_requires_nothing_of_its_requirements() {
    let rendered = partimento::render(&tree("\n[evidence]\nsystem = [\"test\"]\n")).unwrap();
    let process = requirement_file(
        "EX-0001-002",
        "A change of a requirement MUST be reviewed.",
        "",
    );
    assert_eq!(file(&rendered, PROCESS_FILE), process);
    assert!(file(&rendered, SYSTEM_FILE).ends_with("require = [\"test\"]\n"));
}

#[test]
fn a_rendered_set_with_evidence_passes_its_check() {
    let mut set = tree("\n[evidence]\nsystem = [\"implementation\", \"test\"]\nprocess = []\n");
    let rendered = partimento::render(&set).unwrap();
    set.files.extend(rendered.files);
    let options = Options { final_pass: true };
    let report = partimento::check_default(&set, &options);
    assert!(!report.failed(), "{:?}", report.findings);
}

#[test]
fn a_kind_that_duvet_does_not_know_and_a_repeated_kind_are_refused_at_their_lines() {
    let evidence = "\n[evidence]\nsystem = [\"implementation\", \"tests\"]\nprocess = [\"exception\", \"exception\"]\n";
    let findings = partimento::render(&tree(evidence)).unwrap_err();
    let found: Vec<(u32, &str)> = findings
        .iter()
        .map(|finding| (finding.line, finding.message.as_str()))
        .collect();
    let lines_of_spec = SPEC.lines().count() as u32;
    let expected = [
        (
            lines_of_spec + 3,
            "`evidence.system` names `tests`, which isn't one of `implementation`, `statement`, `implication`, `test`, `proof`, `exception`, `assumption`",
        ),
        (lines_of_spec + 4, "`evidence.process` lists `exception` twice"),
    ];
    assert_eq!(found, expected);
}
