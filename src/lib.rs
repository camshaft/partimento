//! Checks and renders structured RFC specifications.
//!
//! The library reads only the [`Tree`] it is given: it doesn't read files, start processes, read
//! the environment or the clock, or print anything, and two checks of the same tree return the
//! same report.

use std::collections::BTreeMap;
use std::fmt;

pub use etude_bytevec::ByteVec;
use serde::Serialize;

mod artifact;
pub mod checks;
pub mod config;
mod diff;
pub mod json;
pub mod logic;
pub mod model;
pub mod registry;
mod render;
mod requirements;
pub mod rules;
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub mod solver;
mod source;

pub use diff::{Binding, Change, ChangeKind, VersionChange, VERSION_RAISED};
pub use requirements::{requirements, Requirement, RequirementSource};

/// The files of a specification tree, by their paths relative to its root, with `/` between the
/// parts of a path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub files: BTreeMap<String, ByteVec>,
}

/// What a check does beyond its rules.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Turns the warnings of unresolved relations into failures.
    pub final_pass: bool,
}

/// Whether a finding fails the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    /// The severity as the text and the JSON output write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// One finding of a rule, at a line of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub severity: Severity,
    pub rule: String,
    pub file: String,
    pub line: u32,
    pub requirement: Option<String>,
    pub message: String,
}

impl Finding {
    /// A finding that fails the check.
    pub fn error(
        rule: &str,
        file: &str,
        line: u32,
        requirement: Option<&str>,
        message: impl Into<String>,
    ) -> Finding {
        let message = message.into();
        Finding::new(Severity::Error, rule, file, line, requirement, message)
    }

    /// A finding that the check reports and that doesn't fail it.
    pub fn warning(
        rule: &str,
        file: &str,
        line: u32,
        requirement: Option<&str>,
        message: impl Into<String>,
    ) -> Finding {
        let message = message.into();
        Finding::new(Severity::Warning, rule, file, line, requirement, message)
    }

    fn new(
        severity: Severity,
        rule: &str,
        file: &str,
        line: u32,
        requirement: Option<&str>,
        message: String,
    ) -> Finding {
        Finding {
            severity,
            rule: rule.to_string(),
            file: file.to_string(),
            line,
            requirement: requirement.map(str::to_string),
            message,
        }
    }
}

/// The text form of a finding: `<severity>[<rule>] <file>:<line>: <requirement>: <message>`,
/// without the requirement's part where the finding isn't about one requirement.
impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let severity = self.severity.as_str();
        let (rule, file, line) = (&self.rule, &self.file, self.line);
        write!(f, "{severity}[{rule}] {file}:{line}: ")?;
        if let Some(requirement) = &self.requirement {
            write!(f, "{requirement}: ")?;
        }
        f.write_str(&self.message)
    }
}

/// The result of a check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Each finding, in the order of its file, its line, its rule, its requirement and its
    /// message.
    pub findings: Vec<Finding>,
    /// The formula set for external tools: each atom, and each formula and condition with the
    /// requirement, the file and the line it comes from. It is empty where the configuration
    /// doesn't load.
    pub formulas: logic::FormulaSet,
}

impl Report {
    /// Whether a finding fails the check.
    pub fn failed(&self) -> bool {
        fails(&self.findings)
    }
}

/// The digest of an artifact's inputs, which a [`Cache`] keeps the artifact under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(pub [u8; 32]);

/// A store of the artifacts a check builds, such as a parsed section, by the digest of their
/// inputs. A cache returns only bytes it was given for the same key, so a check returns the same
/// report with any cache.
pub trait Cache {
    /// The artifact kept under the key, where the cache holds one.
    fn get(&self, key: &Key) -> Option<ByteVec>;

    /// Keeps the artifact under the key.
    fn put(&self, key: Key, artifact: ByteVec);

    /// Whether the cache keeps the artifacts it is handed, true unless the cache answers false. A
    /// check doesn't build an artifact's key or its encoding for a cache that doesn't keep them.
    fn keeps(&self) -> bool {
        true
    }
}

/// The cache that keeps nothing: every artifact is built each time.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoCache;

impl Cache for NoCache {
    fn get(&self, _key: &Key) -> Option<ByteVec> {
        None
    }

    fn put(&self, _key: Key, _artifact: ByteVec) {}

    fn keeps(&self) -> bool {
        false
    }
}

/// Checks the tree without a solver, even if a solver backend is enabled.
pub fn check_default(tree: &Tree, options: &Options) -> Report {
    check_default_cached(tree, options, &NoCache)
}

/// Checks the tree without a solver, keeping the artifacts it builds in `cache`.
pub fn check_default_cached<C: Cache>(tree: &Tree, options: &Options, cache: &C) -> Report {
    check_with(tree, options, cache, checks::build)
}

/// Checks the tree with the legacy solver backend `B`.
#[cfg(any(feature = "batsat", feature = "varisat"))]
#[deprecated(note = "use solver-free checks and verify requirements in external proofs")]
#[allow(deprecated)]
pub fn check<B: solver::Backend + Default>(tree: &Tree, options: &Options) -> Report {
    check_cached::<B, NoCache>(tree, options, &NoCache)
}

/// Checks the tree with the legacy solver backend `B`, keeping its artifacts in `cache`.
#[cfg(any(feature = "batsat", feature = "varisat"))]
#[deprecated(note = "use solver-free checks and verify requirements in external proofs")]
pub fn check_cached<B: solver::Backend + Default, C: Cache>(
    tree: &Tree,
    options: &Options,
    cache: &C,
) -> Report {
    check_with(tree, options, cache, |config, set, findings| {
        checks::check_cached::<B, C>(config, set, cache, findings)
    })
}

fn check_with<C: Cache>(
    tree: &Tree,
    options: &Options,
    cache: &C,
    check: impl FnOnce(&config::Config, &model::Set, &mut Vec<Finding>) -> logic::FormulaSet,
) -> Report {
    let mut findings = Vec::new();
    let mut formulas = logic::FormulaSet::default();
    // A set that breaks a format rule doesn't render, so the drift of its generated files is
    // checked only once its format rules pass. The registry isn't a source of the render, so its
    // findings don't stop the drift check.
    if let Some((config, set)) = load(tree, cache, &mut findings) {
        let renders = !fails(&findings);
        registry::check(tree, &config, &set, &mut findings);
        formulas = check(&config, &set, &mut findings);
        if renders {
            let paths = render::Paths::of(&config.paths);
            let sections = render::sections(&set, &config.evidence);
            let generated = render::generate_cached(paths, &sections, cache);
            findings.extend(render::drift(paths, tree, &generated));
        }
    }
    if options.final_pass {
        for finding in &mut findings {
            if finding.rule == rules::RELATION_UNRESOLVED {
                finding.severity = Severity::Error;
            }
        }
    }
    sort(&mut findings);
    Report { findings, formulas }
}

/// Each requirement added, changed and retired from `base` to `head`, two trees of one set, in
/// the order of its identifier; or, where either tree fails a format rule, each finding that
/// fails, the base's first, with its file's path after the tree's side, `base:` or `head:`; or,
/// where both pass and the head removes an entry of the base's registry, or changes its form, or
/// changes the identifies, format or body_length of a text entry or the identifies, format,
/// multihash or digest_length of a CID entry, a finding of each such entry, with its file's path
/// after `head:`; or, where both pass and the head's registry isn't UTF-8 or doesn't parse, the
/// findings of its read, with its file's path after `head:`; or, where the change adds, changes
/// or retires a requirement of a contract RFC that both trees hold and the RFC's
/// `contract_version` in the head isn't greater than in the base, a finding of
/// [`VERSION_RAISED`] for each such RFC, at the line of its `contract_version` in the head's
/// rfc.toml, with that file's path after `head:`.
pub fn diff(base: &Tree, head: &Tree) -> Result<Vec<Change>, Vec<Finding>> {
    diff::changes(base, head)
}

/// Each contract RFC that both trees hold whose `contract_version` differs from `base` to `head`,
/// in the order of its number; or, where the diff fails, each finding that fails, as [`diff`]
/// returns them.
pub fn contract_versions(base: &Tree, head: &Tree) -> Result<Vec<VersionChange>, Vec<Finding>> {
    diff::contract_versions(base, head)
}

/// Each requirement added, changed and retired, as [`diff`] returns them, and each contract RFC
/// whose `contract_version` differs, as [`contract_versions`] returns them, from one read of each
/// tree; or, where the diff fails, each finding that fails, as [`diff`] returns them.
pub fn diff_with_versions(
    base: &Tree,
    head: &Tree,
) -> Result<(Vec<Change>, Vec<VersionChange>), Vec<Finding>> {
    diff::changes_and_versions(base, head)
}

/// Renders the tree's generated files: the text of each section and one requirement file for each
/// of its requirements, under the paths spec.toml sets. The tree holds the generated files alone.
/// A set that breaks a format rule doesn't render: the error holds the findings of the format
/// rules, in the order of a report.
pub fn render(tree: &Tree) -> Result<Tree, Vec<Finding>> {
    rendered(tree).map(|(_, generated)| generated)
}

/// What a render changes in the tree, which the `render` command carries out: each generated file
/// that the tree doesn't hold byte for byte, and each file of the tree under the generated paths
/// that the render doesn't generate, the files the drift rule reports as stale. A set that breaks
/// a format rule doesn't render: the error holds the findings of the format rules, as [`render`]
/// returns them.
pub fn plan(tree: &Tree) -> Result<Plan, Vec<Finding>> {
    let (paths, generated) = rendered(tree)?;
    let removes = render::stale(render::Paths::of(&paths), tree, &generated)
        .into_iter()
        .map(str::to_string)
        .collect();
    let writes = generated
        .files
        .into_iter()
        .filter(|(path, bytes)| tree.files.get(path) != Some(bytes))
        .collect();
    Ok(Plan {
        writes: Tree { files: writes },
        removes,
    })
}

/// The files a render writes and removes in a tree, as [`plan`] returns them. Only [`plan`] builds
/// one, and its fields are private, so a later field doesn't break a caller.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Plan {
    writes: Tree,
    removes: Vec<String>,
}

impl Plan {
    /// Each generated file that the tree doesn't hold byte for byte, a missing one among them, by
    /// its path, with the bytes the render writes.
    pub fn writes(&self) -> &Tree {
        &self.writes
    }

    /// Each file of the tree under the generated paths that the render doesn't generate, in the
    /// order of its path.
    pub fn removes(&self) -> &[String] {
        &self.removes
    }
}

/// The paths spec.toml sets and the generated files of a tree whose format rules pass, or the
/// findings of the format rules, in the order of a report.
fn rendered(tree: &Tree) -> Result<(config::Paths, Tree), Vec<Finding>> {
    let mut findings = Vec::new();
    match load(tree, &NoCache, &mut findings) {
        Some((config, set)) if !fails(&findings) => {
            let paths = render::Paths::of(&config.paths);
            let generated = render::generate(paths, &render::sections(&set, &config.evidence)).tree;
            Ok((config.paths, generated))
        }
        _ => {
            sort(&mut findings);
            Err(findings)
        }
    }
}

/// Reads the configuration and the RFCs, each section file through `cache`, and checks the
/// format rules.
fn load<C: Cache>(
    tree: &Tree,
    cache: &C,
    findings: &mut Vec<Finding>,
) -> Option<(config::Config, model::Set)> {
    let config = config::load(tree, findings)?;
    let set = model::load_cached(tree, &config, cache, findings);
    rules::check(&config, &set, findings);
    Some((config, set))
}

/// Whether a finding fails the check.
fn fails(findings: &[Finding]) -> bool {
    findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
}

fn sort(findings: &mut [Finding]) {
    findings.sort_by(|a, b| order(a).cmp(&order(b)));
}

fn order(finding: &Finding) -> (&str, u32, &str, Option<&str>, &str) {
    let requirement = finding.requirement.as_deref();
    let (file, rule) = (finding.file.as_str(), finding.rule.as_str());
    let message = finding.message.as_str();
    (file, finding.line, rule, requirement, message)
}
