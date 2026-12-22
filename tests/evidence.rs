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

#[test]
fn direct_export_preserves_identity_policy_and_original_locations() {
    let evidence = "\n[evidence]\nsystem = [\"implementation\", \"test\"]\nprocess = []\n";
    let source = tree(evidence);
    assert!(source.files.keys().all(|path| !path.ends_with(".md")));
    let items = partimento::requirements(&source).unwrap();
    let rendered = partimento::render(&source).unwrap();
    let artifact: serde_json::Value =
        serde_json::from_str(&partimento::json::requirements(&items, "module/spec")).unwrap();
    assert_eq!(artifact["format"], "partimento-requirements");
    assert_eq!(artifact["schema_version"], 1);
    let records = artifact["requirements"].as_array().unwrap();
    assert_eq!(records.len(), 2);

    for (i, (path, id)) in [(SYSTEM_FILE, "EX-0001-001"), (PROCESS_FILE, "EX-0001-002")]
        .into_iter()
        .enumerate()
    {
        let legacy: toml::Value = toml::from_str(&file(&rendered, path)).unwrap();
        let legacy_spec = &legacy["spec"][0];
        let record = &records[i];
        assert_eq!(record["id"], id);
        assert_eq!(
            record["target"],
            format!("module/spec/{}", legacy["target"].as_str().unwrap())
        );
        assert_eq!(record["level"], legacy_spec["level"].as_str().unwrap());
        assert_eq!(record["statement"], legacy_spec["quote"].as_str().unwrap());
        assert_eq!(
            record["require"],
            serde_json::to_value(&legacy_spec["require"]).unwrap()
        );
        let path = "rfcs/0001-rules/01-rules.toml";
        assert_eq!(record["source"]["path"], format!("module/spec/{path}"));
        let line = record["source"]["line"].as_u64().unwrap() as usize;
        assert_eq!(SECTION.lines().nth(line - 1), Some("[[requirement]]"));
        assert_eq!(
            SECTION.lines().nth(line + 2),
            Some(format!("id = \"{id}\"").as_str())
        );
    }

    let no_policy = partimento::requirements(&tree("")).unwrap();
    assert_eq!(no_policy[0].require, None);
    assert_eq!(items[1].require, Some(Vec::new()));
    let mut expected = items.clone();
    expected[0].require = Some(vec!["proof".into()]);
    let changed =
        partimento::requirements(&tree("\n[evidence]\nsystem = [\"proof\"]\nprocess = []\n"))
            .unwrap();
    assert_eq!(changed, expected);
    assert_ne!(
        partimento::json::requirements(&changed, ""),
        partimento::json::requirements(&items, "")
    );
}

#[test]
fn direct_export_retains_parsed_statement_whitespace_and_escaping() {
    let mut input = tree("");
    input.files.insert(
        "rfcs/0001-rules/01-rules.toml".into(),
        ByteVec::from(SECTION.replace(
            "\"The program MUST answer each question.\"",
            "\"  The program MUST answer each \\\"question\\\".  \"",
        )),
    );
    let items = partimento::requirements(&input).unwrap();
    assert_eq!(
        items[0].statement,
        "  The program MUST answer each \"question\".  "
    );
    let json: serde_json::Value =
        serde_json::from_str(&partimento::json::requirements(&items, "")).unwrap();
    assert_eq!(json["requirements"][0]["statement"], items[0].statement);
    assert!(json["requirements"][0]["require"].is_null());
}

#[test]
fn catalog_schema_rejects_wrong_headers_and_missing_policy_field() {
    use partimento_schema::CatalogV1;

    let items = partimento::requirements(&tree("")).unwrap();
    let wire = partimento::json::requirements(&items, "");
    let catalog: CatalogV1 = serde_json::from_str(&wire).unwrap();
    assert_eq!(catalog.requirements, items);
    assert_eq!(serde_json::to_string(&catalog).unwrap(), wire);
    assert!(serde_json::from_str::<CatalogV1>(
        &wire.replace("\"schema_version\":1", "\"schema_version\":2")
    )
    .is_err());
    assert!(
        serde_json::from_str::<CatalogV1>(&wire.replace("partimento-requirements", "unknown"))
            .is_err()
    );
    assert!(serde_json::from_str::<CatalogV1>(&wire.replace("\"require\":null,", "")).is_err());
}

#[cfg(all(feature = "cli", not(target_arch = "wasm32")))]
#[test]
fn cli_requirements_decode_as_the_shared_schema() {
    use partimento_schema::CatalogV1;
    use std::{fs, process::Command};

    let source = tree("\n[evidence]\nprocess = []\n");
    let root = std::env::temp_dir().join(format!("partimento-cli-schema-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = Cleanup(root);
    for (path, bytes) in &source.files {
        let destination = root.0.join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(destination, bytes.copy_to_bytes()).unwrap();
    }

    let output = Command::new(env!("CARGO_BIN_EXE_partimento"))
        .args(["requirements", "--root"])
        .arg(&root.0)
        .args(["--path-prefix", "module/spec"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: CatalogV1 = serde_json::from_slice(&output.stdout).unwrap();
    let items = &catalog.requirements;
    assert_eq!(items[0].id, "EX-0001-001");
    assert_eq!(items[0].require, None);
    assert_eq!(items[1].id, "EX-0001-002");
    assert_eq!(items[1].require, Some(Vec::new()));
    assert_eq!(
        items[0].source.path,
        "module/spec/rfcs/0001-rules/01-rules.toml"
    );
    assert!(items[1].target.starts_with("module/spec/rendered/"));
}
