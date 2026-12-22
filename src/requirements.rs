//! Requirement data from the original specification, without rendering it.

use crate::config::Evidence;
use crate::model::Block;
use crate::{fails, load, render, sort, Binding, Finding, NoCache, Tree};

pub use partimento_schema::{Requirement, RequirementSource};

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
                        requirements.push(Requirement::new(
                            fields.id.to_owned(),
                            render::target(&target, fields.id),
                            fields.statement.to_owned(),
                            fields.level.to_owned(),
                            fields.require.map(<[String]>::to_vec),
                            RequirementSource::new(section.file.clone(), block.line),
                        ));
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
