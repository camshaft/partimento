//! JSON encoding for the requirements catalog.

use crate::Requirement;

/// A Partimento requirements artifact, not a report. Optionally prefixes its tree-relative paths
/// with a normalized directory relative to the enclosing repository.
pub fn requirements(items: &[Requirement], path_prefix: &str) -> String {
    let mut catalog = partimento_schema::CatalogV1::new(items.to_vec());
    if !path_prefix.is_empty() {
        for item in &mut catalog.requirements {
            item.target = format!("{path_prefix}/{}", item.target);
            item.source.path = format!("{path_prefix}/{}", item.source.path);
        }
    }
    serde_json::to_string(&catalog).expect("requirements serialize as strings and integers")
}
