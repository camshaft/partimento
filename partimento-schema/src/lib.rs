//! The versioned requirements catalog emitted by `partimento requirements`.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const FORMAT: &str = "partimento-requirements";
const VERSION: u32 = 1;

/// A `partimento-requirements` catalog at schema version 1.
/// Deserialization rejects other formats and versions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogV1 {
    #[serde(
        serialize_with = "serialize_header",
        deserialize_with = "deserialize_format"
    )]
    format: (),
    #[serde(
        serialize_with = "serialize_version",
        deserialize_with = "deserialize_version"
    )]
    schema_version: (),
    /// Requirements in artifact order.
    pub requirements: Vec<Requirement>,
}

impl CatalogV1 {
    /// Build a version 1 catalog, preserving the order of the supplied records.
    pub fn new(requirements: Vec<Requirement>) -> Self {
        Self {
            format: (),
            schema_version: (),
            requirements,
        }
    }
}

fn serialize_header<S: Serializer>(_: &(), serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(FORMAT)
}

fn deserialize_format<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    let format = String::deserialize(deserializer)?;
    if format == FORMAT {
        Ok(())
    } else {
        Err(serde::de::Error::custom(
            "expected partimento-requirements format",
        ))
    }
}

fn serialize_version<S: Serializer>(_: &(), serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u32(VERSION)
}

fn deserialize_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version == VERSION {
        Ok(())
    } else {
        Err(serde::de::Error::custom(format!(
            "unsupported requirements schema version {version}"
        )))
    }
}

/// The originating requirement table in the input tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RequirementSource {
    /// The original TOML path, relative to the specification tree's root or export prefix.
    pub path: String,
    /// The one-based line of the `[[requirement]]` header.
    pub line: u32,
}

impl RequirementSource {
    /// Identify an authored requirement location.
    pub fn new(path: String, line: u32) -> Self {
        Self { path, line }
    }
}

/// One current requirement and its evidence policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Requirement {
    /// The identifier as declared by the specification.
    pub id: String,
    /// The path and anchor used in citations, whether or not Markdown has been generated.
    pub target: String,
    /// The decoded TOML statement with whitespace preserved.
    pub statement: String,
    /// The normative level.
    pub level: String,
    /// Absent policy (`null`), explicitly empty policy (`[]`), or required citation kinds.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub require: Option<Vec<String>>,
    /// The original location, never a generated file.
    pub source: RequirementSource,
}

impl Requirement {
    /// Build a requirement record without interpreting source or policy.
    pub fn new(
        id: String,
        target: String,
        statement: String,
        level: String,
        require: Option<Vec<String>>,
        source: RequirementSource,
    ) -> Self {
        Self {
            id,
            target,
            statement,
            level,
            require,
            source,
        }
    }
}
