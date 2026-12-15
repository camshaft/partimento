//! Requirement data from the original specification, without rendering it.

use crate::config::Evidence;
use crate::model::Block;
use crate::{fails, load, render, sort, Binding, Finding, NoCache, Tree};

/// The originating requirement table in the input tree.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequirementSource {
    /// The original TOML path, relative to the specification tree's root.
    pub path: String,
    /// The one-based line of the `[[requirement]]` header.
    pub line: u32,
}

/// One current requirement and its evidence policy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Requirement {
    /// The identifier as declared by the specification.
    pub id: String,
    /// The path and anchor used in citations, whether or not the Markdown has been generated.
    pub target: String,
    /// The decoded TOML statement with whitespace preserved.
    pub statement: String,
    /// The normative level.
    pub level: String,
    /// The evidence policy: absent, explicitly empty, or a list of required citation kinds.
    pub require: Option<Vec<String>>,
    /// The original location; never a generated file.
    pub source: RequirementSource,
}

/// Reads a tree's requirements from its TOML, without reading generated files. Returns them in
/// identifier order, or the findings of the same format rules that gate the renderer.
pub fn requirements(tree: &Tree) -> Result<Vec<Requirement>, Vec<Finding>> {
    let mut findings = Vec::new();
    if let Some((config, set)) = load(tree, &NoCache, &mut findings) {
        if !fails(&findings) {
            let mut requirements = Vec::new();
            for rfc in &set.rfcs {
                for section in &rfc.sections {
                    let target = render::section_path(
                        &config.paths.rendered,
                        render::last_part(&rfc.dir),
                        render::section_name(&section.file),
                    );
                    for block in &section.requirements {
                        let fields = Fields::of(block, &config.evidence);
                        requirements.push(Requirement {
                            id: fields.id.to_owned(),
                            target: render::target(&target, fields.id),
                            statement: fields.statement.to_owned(),
                            level: fields.level.to_owned(),
                            require: fields.require.map(<[String]>::to_vec),
                            source: RequirementSource {
                                path: section.file.clone(),
                                line: block.line,
                            },
                        });
                    }
                }
            }
            requirements.sort_by(|a, b| a.id.cmp(&b.id));
            return Ok(requirements);
        }
    }
    sort(&mut findings);
    Err(findings)
}

/// The fields shared by the renderer and direct export.
#[derive(Clone, Debug)]
pub(crate) struct Fields<'a> {
    pub id: &'a str,
    pub level: &'a str,
    pub statement: &'a str,
    pub require: Option<&'a [String]>,
}

impl<'a> Fields<'a> {
    pub(crate) fn of(block: &'a Block, evidence: &'a Evidence) -> Self {
        Self {
            id: block.text("id").unwrap_or_default(),
            level: block.text("level").unwrap_or_default(),
            statement: block.text("statement").unwrap_or_default(),
            require: evidence.of(match block.text("binds_to") {
                Some("process") => Binding::Process,
                _ => Binding::System,
            }),
        }
    }
}
