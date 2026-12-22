//! Structural and reference fixtures, checked through the library and CLI.

#[macro_use]
mod common;

use common::{lines, tree, Fixture};
use partimento::{ByteVec, Options, Tree};

const FIXTURES: &[Fixture] = &[
    fixture!("03-unresolved-relation"),
    fixture!("04-relation-cycle"),
    fixture!(
        "08-system-boundary",
        "rfcs/0200-scheduling/rfc.toml",
        "rfcs/0200-scheduling/01-schedule.toml"
    ),
    fixture!("10-parameter-bounds"),
    fixture!("21-polarity-conflict"),
    fixture!("23-supersedes"),
    fixture!("25-supersedes-bound"),
    fixture!(
        "27-supersedes-findings",
        "rfcs/0200-scheduling/rfc.toml",
        "rfcs/0200-scheduling/01-schedule.toml"
    ),
    fixture!("28-supersedes-cycle"),
    fixture!("29-supersedes-self"),
    fixture!("31-first-level"),
    fixture!(
        "32-bounds-across-rfcs",
        "rfcs/0002-farewells/rfc.toml",
        "rfcs/0002-farewells/01-farewell.toml"
    ),
    fixture!(
        "34-planned-from-directory",
        "rfcs/0002-farewells/rfc.toml",
        "rfcs/0002-farewells/01-farewell.toml"
    ),
    fixture!(
        "35-stored-state",
        "rfcs/0002-farewells/rfc.toml",
        "rfcs/0002-farewells/01-farewell.toml"
    ),
    fixture!("36-parameter-types"),
    fixture!(
        "37-groups-and-versions",
        "rfcs/0002-farewells/rfc.toml",
        "rfcs/0003-replies/rfc.toml",
        "rfcs/0100-transfer/rfc.toml",
        "rfcs/0100-transfer/01-transfer.toml",
        "rfcs/0101-courier/rfc.toml",
        "rfcs/0102-relay/rfc.toml",
        "rfcs/0900-base/rfc.toml"
    ),
    fixture!("39-binding-and-rationale"),
    fixture!("41-permissive-cycle"),
    fixture!("42-permissive-polarity"),
    fixture!("44-sourced-parameter"),
    fixture!("45-sourced-bound"),
];

/// The listed fixture of that name.
fn named(name: &str) -> &'static Fixture {
    let found = FIXTURES.iter().find(|fixture| fixture.name == name);
    found.expect("the fixture is listed")
}

/// The tree with the files that `partimento render` generates from it. A tree whose format rules
/// fail doesn't render, and stays as it is.
fn with_render(mut tree: Tree) -> Tree {
    if let Ok(generated) = partimento::render(&tree) {
        tree.files.extend(generated.files);
    }
    tree
}

/// The fixture's tree with the files that `partimento render` generates from it.
fn rendered(fixture: &Fixture) -> Tree {
    with_render(tree(fixture))
}

#[test]
fn a_final_pass_turns_the_unresolved_relations_into_failures() {
    let options = Options { final_pass: true };
    let warning = "warning[relation-unresolved]";
    let error = "error[relation-unresolved]";
    for fixture in FIXTURES {
        let report = partimento::check(&rendered(fixture), &options);
        let expected = fixture.expected.replace(warning, error);
        assert_eq!(lines(&report), expected, "{}", fixture.name);
        let fails = expected.lines().any(|line| line.starts_with("error"));
        assert_eq!(report.failed(), fails, "{}", fixture.name);
    }
}

/// The path of RFC 0001's first section file.
const GREETING: &str = "rfcs/0001-greetings/01-greeting.toml";

/// The path of the section file that [`a_polarity_conflict_is_found_once_for_each_pair`] adds
/// beside the polarity fixture's.
const STREAMS_PATH: &str = "rfcs/0001-greetings/02-streams.toml";

/// A section file whose requirement EX-0001-004, at line 8, is forbidden at MUST and leads to
/// EX-0001-001; whose EX-0001-005 and EX-0001-006, at lines 17 and 26, are required at MUST and
/// lead to each other, and through EX-0001-006 to EX-0001-004 and EX-0001-008; whose
/// EX-0001-007 is required at SHOULD and leads to EX-0001-004; and whose EX-0001-008 is
/// forbidden at SHOULD.
const STREAMS: &str = r#"[section]
anchor = "streams"
title = "Streams"
problem = "A person who reads the program's output can't tell its streams apart."
motivation = "Each stream carries one kind of line."

[[requirement]]
id = "EX-0001-004"
level = "MUST"
polarity = "forbidden"
statement = "The program MUST NOT print a log line to the output stream."
relations = [{ kind = "depends_on", target = "EX-0001-001" }]
binds_to = "system"
rationale = "The tests need this requirement."

[[requirement]]
id = "EX-0001-005"
level = "MUST"
polarity = "required"
statement = "The program MUST print each log line to the log file."
relations = [{ kind = "depends_on", target = "EX-0001-006" }]
binds_to = "system"
rationale = "The tests need this requirement."

[[requirement]]
id = "EX-0001-006"
level = "MUST"
polarity = "required"
statement = "The program MUST open the log file when it starts."
relations = [
  { kind = "depends_on", target = "EX-0001-005" },
  { kind = "depends_on", target = "EX-0001-004" },
  { kind = "depends_on", target = "EX-0001-008" },
]
binds_to = "system"
rationale = "The tests need this requirement."

[[requirement]]
id = "EX-0001-007"
level = "SHOULD"
polarity = "required"
statement = "The program SHOULD print the time on each log line."
relations = [{ kind = "depends_on", target = "EX-0001-004" }]
binds_to = "system"
rationale = "The tests need this requirement."

[[requirement]]
id = "EX-0001-008"
level = "SHOULD"
polarity = "forbidden"
statement = "The program SHOULD NOT print a blank log line."
binds_to = "system"
rationale = "The tests need this requirement."
"#;

#[test]
fn a_polarity_conflict_is_found_once_for_each_pair() {
    let mut tree = tree(named("21-polarity-conflict"));
    let path = STREAMS_PATH.to_string();
    tree.files.insert(path, ByteVec::from(STREAMS.to_string()));
    let tree = with_render(tree);
    // EX-0001-005 and EX-0001-006 lead to EX-0001-004, and through it, EX-0001-001 and
    // EX-0001-002 to the fixture's EX-0001-003, though their own relations form a cycle. The
    // relation from EX-0001-004 starts at a forbidden requirement, EX-0001-007 is required at
    // SHOULD and EX-0001-008 is forbidden at SHOULD, so none of them adds a finding.
    let rule = "error[polarity-conflict]";
    let lead = |file: &str, line: u32, id: &str, to: &str| {
        format!(
            "{rule} {file}:{line}: {id}: the requirement is required at MUST, and its relations \
             lead to `{to}`, which is forbidden at MUST\n"
        )
    };
    let expected = [
        lead(GREETING, 10, "EX-0001-001", "EX-0001-003"),
        lead(GREETING, 19, "EX-0001-002", "EX-0001-003"),
        lead(STREAMS_PATH, 17, "EX-0001-005", "EX-0001-003"),
        lead(STREAMS_PATH, 17, "EX-0001-005", "EX-0001-004"),
        lead(STREAMS_PATH, 26, "EX-0001-006", "EX-0001-003"),
        lead(STREAMS_PATH, 26, "EX-0001-006", "EX-0001-004"),
    ]
    .concat();
    let report = partimento::check(&tree, &Options::default());
    assert_eq!(lines(&report), expected);
    assert!(report.failed());
}

#[test]
fn render_drift_is_reported_alongside_reference_failures() {
    let fixture = named("04-relation-cycle");
    let tree = tree(fixture);
    let report = partimento::check(&tree, &Options::default());
    assert!(report.failed());
    assert!(report
        .findings
        .iter()
        .any(|finding| finding.rule == "relation-cycle"));
    assert!(report
        .findings
        .iter()
        .any(|finding| finding.rule == "drift"));
}

#[test]
fn solver_only_fields_are_not_silently_ignored() {
    let fixture = named("21-polarity-conflict");
    for (key, value) in [
        ("logic", r#"["EX-0001-001"]"#),
        ("conditions", r#"["EX-0001-001"]"#),
        ("compose", r#""atomic""#),
        ("parts", "[]"),
    ] {
        let mut tree = tree(fixture);
        let file = tree
            .files
            .get_mut(GREETING)
            .expect("the fixture holds the greeting");
        let input = file.copy_to_bytes();
        let input = std::str::from_utf8(&input).expect("the fixture is UTF-8");
        *file = ByteVec::from(format!("{input}\n{key} = {value}\n"));
        let report = partimento::check(&tree, &Options::default());
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.rule == "field-unknown"
                    && finding.message.starts_with(&format!("`{key}` isn't"))),
            "{key}: {report:?}"
        );
        assert!(report.failed());
    }
}

#[cfg(feature = "cli")]
mod binary {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    use partimento::Tree;

    use super::{rendered, FIXTURES};

    fn run(args: &[&str]) -> Output {
        let program = env!("CARGO_BIN_EXE_partimento");
        let output = Command::new(program).args(args).output();
        output.expect("the command runs")
    }

    /// An empty directory under the build's temporary directory, for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the directory is made");
        dir
    }

    /// Writes the tree's files into `dir`, each at its path in the tree.
    fn write_tree(dir: &Path, tree: &Tree) {
        for (path, bytes) in &tree.files {
            let file = dir.join(path);
            let parent = file.parent().expect("the file is in a directory");
            std::fs::create_dir_all(parent).expect("the directory is made");
            let data = bytes.copy_to_bytes().to_vec();
            std::fs::write(file, data).expect("the file is written");
        }
    }

    #[test]
    fn each_fixture_prints_its_expected_findings() {
        for fixture in FIXTURES {
            let dir = scratch(&format!("checks-{}", fixture.name));
            write_tree(&dir, &rendered(fixture));
            let output = run(&["check", "--root", dir.to_str().expect("the path is UTF-8")]);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let expected = fixture.expected;
            assert_eq!(stdout, expected, "{}", fixture.name);
            let code = i32::from(expected.lines().any(|line| line.starts_with("error")));
            assert_eq!(output.status.code(), Some(code), "{}", fixture.name);
            assert!(output.stderr.is_empty(), "{}", fixture.name);
        }
    }

    #[test]
    fn removed_cli_flags_fail_instead_of_being_ignored() {
        for flag in ["--solve", "--formulas"] {
            let output = run(&["check", flag]);
            assert_eq!(output.status.code(), Some(2));
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("isn't an argument of"));
        }
    }
}
