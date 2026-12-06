//! The CID entries of the registry of identifier kinds, through fixture 50-cid-registry, whose
//! spec.toml sets `paths.registry` and `registry.codecs`, from 0x300000 to 0x3FFFFF, and whose
//! section file names the kinds `a workspace`, `a blob` and `a greeting`, each with format 1:
//! the check of the fixture, whose registry holds a CID entry of a workspace, under the identity
//! multihash, a CID entry of a blob, under sha2-256, and a text entry of a greeting; of a registry
//! whose entries each break one rule; of the ends of each range; of a set without
//! `registry.codecs`; of a kind table without its CID entry; the checks of `registry.codecs` in
//! spec.toml; and the diff of a change that removes or alters a CID entry, that changes its codec,
//! that changes the form of an entry, that only adds, and of a head without a registry.
//!
//! The library's tests build each tree in memory from files embedded at compile time, so they
//! read no file and run on wasm32 too.

use partimento::config::{self, CodecRange};
use partimento::{registry, ByteVec, Options, Report, Tree};

/// One file of the fixture, by its path in the fixture's tree and its text.
macro_rules! embed {
    ($path:literal) => {
        (
            $path,
            include_str!(concat!("fixtures/50-cid-registry/", $path)),
        )
    };
}

/// The path of the registry that the fixture's spec.toml sets, at its line 9.
const REGISTRY: &str = "registry/identifiers.toml";

/// The fixture's spec.toml, whose line 12 sets `registry.codecs`.
const SPEC: &str = include_str!("fixtures/50-cid-registry/spec.toml");

/// The line of the fixture's spec.toml that sets `registry.codecs`.
const CODECS: &str = "codecs = { min = 0x300000, max = 0x3FFFFF }";

/// The fixture's registry: the CID entry of codec 0x300001 at line 3, of `a workspace`, with its
/// identifies at line 5, its format at line 6, its multihash at line 7 and its digest_length at
/// line 8; the CID entry of codec 0x300002 at line 11, of `a blob`; and the text entry `g` at line
/// 19, of `a greeting`.
const ENTRIES: &str = include_str!("fixtures/50-cid-registry/registry/identifiers.toml");

/// The fixture's sources. Its RFC 1 holds EX-0001-001 and EX-0001-002, and retires EX-0001-003.
const FILES: &[(&str, &str)] = &[
    ("spec.toml", SPEC),
    embed!("rfcs/index.toml"),
    embed!("rfcs/0001-workspaces/rfc.toml"),
    embed!("rfcs/0001-workspaces/01-identifiers.toml"),
    (REGISTRY, ENTRIES),
];

/// A registry whose first three entries are the fixture's, and each entry after them breaks one
/// rule.
const BROKEN: &str = include_str!("fixtures/50-cid-registry/cases/broken.toml");

/// The findings the check prints for the fixture with [`BROKEN`] as its registry.
const BROKEN_EXPECTED: &str = include_str!("fixtures/50-cid-registry/cases/expected.txt");

/// The registry of a change from the fixture that changes the digest_length of the entry of codec
/// 0x300001, at its line 9, removes the entry of codec 0x300002, makes the text entry `g` the CID
/// entry of codec 0x300003, at its line 12, and adds the entry of codec 0x300004.
const HEAD: &str = include_str!("fixtures/50-cid-registry/cases/head.toml");

/// The findings of the diff from the fixture to the fixture with [`HEAD`] as its registry.
const HEAD_EXPECTED: &str = "\
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of codec \
0x300002, which the base holds at line 11
error[registry-kept] head:registry/identifiers.toml:9: the entry of codec 0x300001 changes its \
digest_length, which a change of the set doesn't change
error[registry-kept] head:registry/identifiers.toml:12: the entry of code `g` becomes the CID \
entry of codec 0x300003, and a change of the set doesn't change an entry's form
";

/// The fixture's sources, with the files that `partimento render` generates from them.
fn fixture() -> Tree {
    let mut tree = Tree::default();
    for (path, text) in FILES {
        let bytes = ByteVec::from(text.to_string());
        tree.files.insert(path.to_string(), bytes);
    }
    let generated = partimento::render(&tree).expect("the fixture renders");
    tree.files.extend(generated.files);
    tree
}

/// The fixture with `text` as its registry.
fn with_registry(text: &str) -> Tree {
    let mut tree = fixture();
    let bytes = ByteVec::from(text.to_string());
    tree.files.insert(REGISTRY.to_string(), bytes);
    tree
}

/// The fixture with its spec.toml's `old` replaced by `new`.
fn with_spec(old: &str, new: &str) -> Tree {
    assert!(SPEC.contains(old), "spec.toml holds {old:?}");
    let spec = SPEC.replace(old, new);
    let mut tree = fixture();
    tree.files
        .insert("spec.toml".to_string(), ByteVec::from(spec));
    tree
}

/// The fixture with its spec.toml's line 12, which sets `registry.codecs`, replaced by `line`.
fn with_codecs_line(line: &str) -> Tree {
    with_spec(CODECS, line)
}

/// The fixture's registry with the first `old` replaced by `new`.
fn entries_with(old: &str, new: &str) -> String {
    let entries = ENTRIES.replacen(old, new, 1);
    assert_ne!(entries, ENTRIES, "the registry holds {old:?}");
    entries
}

fn check(tree: &Tree) -> Report {
    partimento::check_default(tree, &Options::default())
}

/// The findings as the command prints them, one a line.
fn lines(findings: &[partimento::Finding]) -> String {
    let mut text = String::new();
    for finding in findings {
        text.push_str(&finding.to_string());
        text.push('\n');
    }
    text
}

#[test]
fn the_fixture_holds_cid_entries_beside_a_text_entry() {
    let config = config::load(&fixture(), &mut Vec::new()).expect("spec.toml loads");
    let range = CodecRange {
        min: 0x300000,
        max: 0x3FFFFF,
    };
    assert_eq!(config.registry.codecs, Some(range));
    let report = check(&fixture());
    assert!(report.findings.is_empty(), "{}", lines(&report.findings));
    assert!(!report.failed());
}

#[test]
fn each_broken_entry_fails_at_its_line() {
    let report = check(&with_registry(BROKEN));
    assert_eq!(lines(&report.findings), BROKEN_EXPECTED);
    assert!(report.failed());
    for finding in &report.findings {
        assert_eq!(finding.rule, registry::RULE, "{finding}");
        assert_eq!(finding.file, REGISTRY, "{finding}");
        assert!(finding.requirement.is_none(), "{finding}");
    }
}

#[test]
fn the_ends_of_each_range_pass() {
    // The least and the greatest codec of `registry.codecs`, the longest identity digest, and the
    // shortest digest.
    let cases: [&[(&str, &str)]; 3] = [
        &[
            ("codec = 0x300001", "codec = 0x300000"),
            ("codec = 0x300002", "codec = 0x3FFFFF"),
        ],
        &[("digest_length = 16", "digest_length = 127")],
        &[("digest_length = 16", "digest_length = 1")],
    ];
    for changes in cases {
        let mut entries = ENTRIES.to_string();
        for (old, new) in changes {
            assert!(entries.contains(old), "the registry holds {old:?}");
            entries = entries.replacen(old, new, 1);
        }
        let report = check(&with_registry(&entries));
        assert!(
            report.findings.is_empty(),
            "{changes:?}: {}",
            lines(&report.findings)
        );
    }
}

#[test]
fn a_set_without_registry_codecs_holds_any_codec_that_a_varint_holds() {
    // Without `registry.codecs`, a codec outside multicodec's range for private use passes: the
    // least code, the greatest that a multicodec varint holds, and multicodec's own code of raw
    // bytes, written in decimal. spec.toml holds a `[registry]` without codecs, or no
    // `[registry]`.
    let table = format!("[registry]\n{CODECS}\n");
    for (old, new) in [(CODECS, ""), (table.as_str(), "")] {
        let mut tree = with_spec(old, new);
        let config = config::load(&tree, &mut Vec::new()).expect("spec.toml loads");
        assert_eq!(config.registry.codecs, None, "{old:?}");
        let entries = ENTRIES
            .replacen("codec = 0x300001", "codec = 0", 1)
            .replacen("codec = 0x300002", "codec = 0x7FFFFFFFFFFFFFFF", 1);
        let raw = "\n[[entry]]\ncodec = 85\nidentifies = \"a chunk\"\nformat = 1\n\
                   multihash = \"sha2-256\"\ndigest_length = 32\ndefined_by = \"EX-0001-002\"\n";
        let registry = format!("{entries}{raw}");
        tree.files
            .insert(REGISTRY.to_string(), ByteVec::from(registry));
        let expected = "error[registry] registry/identifiers.toml:28: identifies is `a chunk`, \
                        which isn't a kind table's name\n";
        assert_eq!(lines(&check(&tree).findings), expected, "{old:?}");
    }
}

#[test]
fn a_kind_table_without_its_cid_entry_fails_at_its_formats() {
    let blob = "[[entry]]\ncodec = 0x300002\nidentifies = \"a blob\"\nformat = 1\n\
                multihash = \"sha2-256\"\ndigest_length = 32\ndefined_by = \"EX-0001-002\"\n\n";
    let report = check(&with_registry(&entries_with(blob, "")));
    let expected = "\
error[registry] rfcs/0001-workspaces/01-identifiers.toml:14: the kind `a blob` has format 1, and \
the registry `registry/identifiers.toml` doesn't hold an entry of identifies `a blob` and format 1
";
    assert_eq!(lines(&report.findings), expected);
    assert!(report.failed());
}

#[test]
fn registry_codecs_that_dont_hold_a_range_of_codes_fail_at_their_line() {
    let cases = [
        (
            "codecs = { min = 0x3FFFFF, max = 0x300000 }",
            "`registry.codecs` runs from 0x3fffff down to 0x300000",
        ),
        (
            "codecs = { min = -1, max = 0x3FFFFF }",
            "`registry.codecs.min` is -1, which isn't a whole number of at least 0",
        ),
        (
            "codecs = { min = 0x300000, max = -2 }",
            "`registry.codecs.max` is -2, which isn't a whole number of at least 0",
        ),
    ];
    for (line, message) in cases {
        let report = check(&with_codecs_line(line));
        let expected = format!("error[config] spec.toml:12: {message}\n");
        assert_eq!(lines(&report.findings), expected, "{line}");
        assert!(report.failed(), "{line}");
    }
}

#[test]
fn registry_codecs_of_another_form_dont_parse() {
    // Codecs without a max, codecs with a field other than min and max, codecs that are a text,
    // and a key of `[registry]` other than codecs, each on line 12.
    let cases = [
        "codecs = { min = 0x300000 }",
        "codecs = { min = 0x300000, max = 0x3FFFFF, step = 1 }",
        "codecs = \"0x300000 to 0x3FFFFF\"",
        "multihashes = [\"identity\"]",
    ];
    for line in cases {
        let report = check(&with_codecs_line(line));
        assert_eq!(
            report.findings.len(),
            1,
            "{line}: {}",
            lines(&report.findings)
        );
        let finding = &report.findings[0];
        assert_eq!(finding.rule, "parse", "{line}");
        assert_eq!(finding.file, "spec.toml", "{line}");
        assert_eq!(finding.line, 12, "{line}");
        assert!(report.failed(), "{line}");
    }
}

#[test]
fn a_change_that_removes_or_alters_a_cid_entry_or_changes_a_form_fails_the_diff() {
    let (base, head) = (fixture(), with_registry(HEAD));
    let findings = partimento::diff(&base, &head).expect_err("the change alters the registry");
    assert_eq!(lines(&findings), HEAD_EXPECTED);
    for finding in &findings {
        assert_eq!(finding.rule, registry::KEPT, "{finding}");
    }
    let versions = partimento::contract_versions(&base, &head);
    assert_eq!(
        lines(&versions.expect_err("the change alters it")),
        HEAD_EXPECTED
    );
    let both = partimento::diff_with_versions(&base, &head);
    assert_eq!(
        lines(&both.expect_err("the change alters it")),
        HEAD_EXPECTED
    );
}

#[test]
fn a_change_of_each_kept_field_of_a_cid_entry_fails_the_diff() {
    let cases = [
        (
            "identifies = \"a workspace\"",
            "identifies = \"a session\"",
            5,
            "identifies",
        ),
        ("format = 1", "format = 2", 6, "format"),
        (
            "multihash = \"identity\"",
            "multihash = \"sha2-256\"",
            7,
            "multihash",
        ),
        (
            "digest_length = 16",
            "digest_length = 17",
            8,
            "digest_length",
        ),
    ];
    for (old, new, line, field) in cases {
        let head = with_registry(&entries_with(old, new));
        let findings = partimento::diff(&fixture(), &head).expect_err(field);
        let expected = format!(
            "error[registry-kept] head:registry/identifiers.toml:{line}: the entry of codec \
             0x300001 changes its {field}, which a change of the set doesn't change\n"
        );
        assert_eq!(lines(&findings), expected, "{field}");
    }
}

#[test]
fn a_change_of_a_codec_removes_its_entry() {
    let head = with_registry(&entries_with("codec = 0x300001", "codec = 0x300009"));
    let findings = partimento::diff(&fixture(), &head).expect_err("the change removes it");
    let expected = "\
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of codec \
0x300001, which the base holds at line 3
";
    assert_eq!(lines(&findings), expected);
}

#[test]
fn a_cid_entry_that_becomes_a_text_entry_fails_the_diff() {
    let cid = "codec = 0x300001\nidentifies = \"a workspace\"\nformat = 1\n\
               multihash = \"identity\"\ndigest_length = 16\n";
    let text = "code = \"w\"\nidentifies = \"a workspace\"\nformat = 1\n\
                body_length = { min = 22, max = 22 }\n";
    let head = with_registry(&entries_with(cid, text));
    let findings = partimento::diff(&fixture(), &head).expect_err("the change alters its form");
    let expected = "\
error[registry-kept] head:registry/identifiers.toml:3: the entry of codec 0x300001 becomes the \
text entry of code `w`, and a change of the set doesn't change an entry's form
";
    assert_eq!(lines(&findings), expected);
}

#[test]
fn a_cid_entry_that_gains_a_code_isnt_a_cid_entry_of_its_codec() {
    // The head's entry of codec 0x300001 holds a code too, so it holds the fields of both forms,
    // which the check of the head reports, and the head doesn't hold a CID entry of that codec.
    let head = with_registry(&entries_with(
        "codec = 0x300001\n",
        "codec = 0x300001\ncode = \"w\"\n",
    ));
    let findings = partimento::diff(&fixture(), &head).expect_err("the change removes it");
    let expected = "\
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of codec \
0x300001, which the base holds at line 3
";
    assert_eq!(lines(&findings), expected);
}

#[test]
fn a_change_that_adds_a_cid_entry_or_changes_its_defined_by_or_how_it_writes_its_codec_passes() {
    // The change adds format 2 to the kind `a workspace`, and its CID entry, writes the codec of
    // the entry of a workspace in decimal, and changes the defined_by of the entry of a blob.
    let added = "\n[[entry]]\ncodec = 0x300005\nidentifies = \"a workspace\"\nformat = 2\n\
                 multihash = \"sha2-256\"\ndigest_length = 32\ndefined_by = \"EX-0001-002\"\n";
    let entries = entries_with("codec = 0x300001", "codec = 3145729");
    let defined_by = "codec = 0x300002\nidentifies = \"a blob\"\nformat = 1\n\
                      multihash = \"sha2-256\"\ndigest_length = 32\ndefined_by = \"EX-0001-002\"";
    assert!(entries.contains(defined_by), "the registry holds the blob");
    let changed = defined_by.replace("EX-0001-002", "EX-0001-001");
    let entries = entries.replacen(defined_by, &changed, 1);
    let mut head = with_registry(&format!("{entries}{added}"));
    let section_file = "rfcs/0001-workspaces/01-identifiers.toml";
    let section = FILES[3].1;
    let formats = "name = \"a workspace\"\nformats = [1]";
    assert!(
        section.contains(formats),
        "the section file holds the formats"
    );
    let section = section.replacen(formats, "name = \"a workspace\"\nformats = [1, 2]", 1);
    head.files
        .insert(section_file.to_string(), ByteVec::from(section));
    let changes = partimento::diff(&fixture(), &head).expect("the change keeps each entry");
    assert!(changes.is_empty(), "{changes:?}");
    let report = check(&head);
    assert!(report.findings.is_empty(), "{}", lines(&report.findings));
}

#[test]
fn a_head_without_a_registry_removes_each_entry_of_either_form() {
    let mut head = fixture();
    let set = format!("registry = \"{REGISTRY}\"");
    let spec = SPEC.replace(&set, "");
    assert_ne!(spec, SPEC, "spec.toml sets the registry");
    head.files
        .insert("spec.toml".to_string(), ByteVec::from(spec));
    head.files.remove(REGISTRY);
    let findings = partimento::diff(&fixture(), &head).expect_err("the change removes them");
    let expected = "\
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of code `g`, \
which the base holds at line 19
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of codec \
0x300001, which the base holds at line 3
error[registry-kept] head:registry/identifiers.toml:1: the change removes the entry of codec \
0x300002, which the base holds at line 11
";
    assert_eq!(lines(&findings), expected);
}

#[cfg(feature = "cli")]
mod binary {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    use partimento::Tree;

    use super::{fixture, with_registry, BROKEN, BROKEN_EXPECTED, HEAD, HEAD_EXPECTED};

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
    fn write(dir: &Path, tree: &Tree) {
        for (path, bytes) in &tree.files {
            let file = dir.join(path);
            let parent = file.parent().expect("the file is in a directory");
            std::fs::create_dir_all(parent).expect("the directory is made");
            let data = bytes.copy_to_bytes().to_vec();
            std::fs::write(file, data).expect("the file is written");
        }
    }

    #[test]
    fn the_command_checks_cid_entries() {
        let dir = scratch("cid-registry-read");
        write(&dir, &fixture());
        let dir = dir.to_str().expect("the path is UTF-8");
        let output = run(&["check", "--root", dir]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert_eq!(output.status.code(), Some(0));
    }

    #[test]
    fn the_command_prints_the_findings_of_broken_cid_entries() {
        let dir = scratch("cid-registry-broken");
        write(&dir, &with_registry(BROKEN));
        let dir = dir.to_str().expect("the path is UTF-8");
        let output = run(&["check", "--root", dir]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), BROKEN_EXPECTED);
        assert_eq!(output.status.code(), Some(1));
    }

    #[test]
    fn the_command_prints_the_diff_of_a_change_that_alters_a_cid_entry() {
        let root = scratch("cid-registry-diff");
        let (base, head) = (root.join("base"), root.join("head"));
        write(&base, &fixture());
        write(&head, &with_registry(HEAD));
        let base = base.to_str().expect("the path is UTF-8");
        let head = head.to_str().expect("the path is UTF-8");
        let output = run(&["diff", base, head]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), HEAD_EXPECTED);
        assert_eq!(output.status.code(), Some(1));
    }

    #[test]
    fn the_json_of_the_diff_writes_each_codec_in_hexadecimal() {
        let root = scratch("cid-registry-diff-json");
        let (base, head) = (root.join("base"), root.join("head"));
        write(&base, &fixture());
        write(&head, &with_registry(HEAD));
        let base = base.to_str().expect("the path is UTF-8");
        let head = head.to_str().expect("the path is UTF-8");
        let output = run(&["diff", base, head, "--format", "json"]);
        assert_eq!(output.status.code(), Some(1));
        let findings: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("the output is JSON");
        let messages: Vec<&str> = findings
            .as_array()
            .expect("the output is an array")
            .iter()
            .map(|finding| finding["message"].as_str().expect("a message"))
            .collect();
        let expected = [
            "the change removes the entry of codec 0x300002, which the base holds at line 11",
            "the entry of codec 0x300001 changes its digest_length, which a change of the set \
             doesn't change",
            "the entry of code `g` becomes the CID entry of codec 0x300003, and a change of the \
             set doesn't change an entry's form",
        ];
        assert_eq!(messages, expected);
    }
}
