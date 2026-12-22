//! Times a structural check of 2,500 generated requirements without a time threshold.

use std::time::Instant;

use partimento::{ByteVec, Options, Tree};

/// The RFCs of the generated set.
const RFCS: usize = 25;
/// The section files of each RFC.
const PARTS: usize = 4;
/// The requirements of each section file.
const REQUIREMENTS: usize = 25;

/// The configuration the fixtures under tests/fixtures hold.
const SPEC: &str = r#"prefix = "EX"
levels = ["MUST", "SHOULD", "MAY"]
implementation_terms = ["sqlite", "message queue"]

[paths]
rfcs = "rfcs"
rendered = "rendered"
requirements = ".duvet/requirements"

[[system]]
name = "core"
first = 1
last = 99

[contracts]
name = "contracts"
first = 100
last = 199
"#;

/// The identifier of requirement `n` of the RFC.
fn id(rfc: usize, n: usize) -> String {
    format!("EX-{rfc:04}-{n:03}")
}

/// A relation of a requirement block, as an inline table.
fn relation(kind: &str, target: String) -> String {
    format!("{{ kind = \"{kind}\", target = \"{target}\" }}")
}

/// Requirement `k` of the section file `part` of the RFC. Each requirement but the first of its
/// section depends on the one before it, and a few add an implication.
fn requirement(rfc: usize, part: usize, k: usize) -> String {
    let n = (part - 1) * REQUIREMENTS + k;
    let mut lines = vec![
        String::new(),
        "[[requirement]]".to_string(),
        format!("id = \"{}\"", id(rfc, n)),
        "level = \"MUST\"".to_string(),
        "polarity = \"required\"".to_string(),
        format!("statement = \"The program MUST record event {n} of part {part}.\""),
        "binds_to = \"system\"".to_string(),
        "rationale = \"The tests need this requirement.\"".to_string(),
    ];
    let mut relations = Vec::new();
    if k > 1 {
        relations.push(relation("depends_on", id(rfc, n - 1)));
    }
    if k == 7 || k == 17 {
        relations.push(relation("implies", id(rfc, n - 2)));
    }
    if !relations.is_empty() {
        lines.push(format!("relations = [{}]", relations.join(", ")));
    }
    lines.join("\n") + "\n"
}

/// The section file `part` of the RFC, with its requirements.
fn section(rfc: usize, part: usize) -> String {
    let mut text = format!(
        "[section]\nanchor = \"part-{rfc}-{part}\"\ntitle = \"Part {part}\"\n\
         problem = \"The program loses the events of part {part}.\"\n\
         motivation = \"A record of each event keeps it.\"\n"
    );
    for k in 1..=REQUIREMENTS {
        text.push_str(&requirement(rfc, part, k));
    }
    text
}

/// The generated set, with the files that `partimento render` generates from it.
fn generated() -> Tree {
    let mut files = vec![("spec.toml".to_string(), SPEC.to_string())];
    let mut index = String::new();
    for rfc in 1..=RFCS {
        let entry = format!(
            "[[rfc]]\nnumber = {rfc}\ntitle = \"Generated {rfc}\"\n\
             area = \"core\"\n\n"
        );
        index.push_str(&entry);
        let dir = format!("rfcs/{rfc:04}-generated");
        let meta = format!(
            "number = {rfc}\ntitle = \"Generated {rfc}\"\narea = \"core\"\n\
             abstract = \"How the program records the events of RFC {rfc}.\"\nretired = []\n"
        );
        files.push((format!("{dir}/rfc.toml"), meta));
        for part in 1..=PARTS {
            files.push((format!("{dir}/{part:02}-part.toml"), section(rfc, part)));
        }
    }
    files.push(("rfcs/index.toml".to_string(), index));
    let mut tree = Tree::default();
    for (path, text) in files {
        tree.files.insert(path, ByteVec::from(text));
    }
    match partimento::render(&tree) {
        Ok(generated) => tree.files.extend(generated.files),
        Err(findings) => panic!("the generated set doesn't render: {findings:?}"),
    }
    tree
}

fn main() {
    let tree = generated();
    let count = RFCS * PARTS * REQUIREMENTS;
    let start = Instant::now();
    let report = partimento::check(&tree, &Options::default());
    assert!(report.findings.is_empty(), "{:#?}", report.findings);
    let millis = start.elapsed().as_secs_f64() * 1000.0;
    println!("check of {count} generated requirements: {millis:.1} ms");
}
