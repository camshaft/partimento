//! The artifacts a check keeps in a [`Cache`](crate::Cache): the key each one is kept under and
//! its encoding.
//!
//! The artifact of a section file is its load: its section, where the file parses, and the
//! findings its read reports. Its key is the SHA-256 of the crate's version, the identity of the
//! build's code, the digest of the probes' loads, the encoding's version, the file's path and its
//! bytes, each after its length, so that a change to any of them makes another key. Its encoding
//! ends with the SHA-256 of the bytes before it, and the check reads the file again where a cache
//! returns bytes that don't decode to a whole load, so a damaged entry doesn't change a report.
//!
//! Two artifacts follow from the set's loads. The result of checks 1 and 2 for the set's formulas
//! is kept under a key of the backend's type name, the formulas and the conditions' atoms, a
//! conflict too: a conflict's minimal subset starts from the backend's core, so a result kept for
//! one backend isn't read for another. The files a section generates are kept under a
//! key of each part of the section that a render reads and of the two paths the files go under.
//! Their keys hold the crate's version and the build's identity too, and each of their encodings
//! ends with its digest, as a section's load does.

#[cfg(test)]
mod build_identity;
mod sha256;

use std::sync::OnceLock;

use toml::Value;

#[cfg(any(feature = "batsat", feature = "varisat"))]
use crate::checks::Consistency;
#[cfg(any(feature = "batsat", feature = "varisat"))]
use crate::logic::{Formula, FormulaSet};
use crate::model::{load_section, Block, Field, Located, Section, Source};
use crate::render::{Generated, Paths, Section as Rendered};
use crate::{ByteVec, Finding, Key, Severity};

/// The crate's version, which each key holds, so that a new version builds each artifact again.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The identity of the code this build compiles, which each key holds: the SHA-256, in hex, that
/// build.rs computes over each file under src/, Cargo.toml and the Cargo.lock beside it. A change
/// to the code that loads a section file, such as `model::load_section`, `source::text`,
/// `source::parse` or this encoding, to the features Cargo.toml sets for `toml`, or to the `toml`
/// version in that lock, makes another identity, so a build with such a change doesn't read an
/// earlier build's entries from a cache. A build of this crate as a dependency of another
/// workspace resolves its dependencies with that workspace's lock, and turns on each feature of
/// `toml` that the workspace's other packages ask for, and a `cargo install` without `--locked`
/// resolves its dependencies again; build.rs doesn't read the lock or the features either build
/// compiles `toml` with. Where such a build compiles another `toml` version or feature, each key
/// still changes where that version or feature changes the load of one of the `PROBES`, since
/// each key holds the digest of their loads. A `toml` version or feature that changes the load
/// of another file and doesn't change the load of a probe keeps each key, so a build with it can
/// read the entries of a build without it from the same cache.
const BUILD: &str = env!("PARTIMENTO_BUILD");

/// The version of the encoding, which each key holds. A change to this encoding, or to the code
/// that loads a section file, makes another `BUILD` and so another key, and leaves this version as
/// it is. `BUILD` states where a change to `toml` doesn't make another `BUILD`, and how each key
/// holds that change.
const ENCODING: u32 = 1;

/// The first part of a section file's key, which no other kind of artifact's key starts with.
const SECTION: &[u8] = b"partimento section load";

/// The bytes of the digest that ends an encoding.
const DIGEST: usize = 32;

/// The first part of the key of checks 1 and 2's result for a formula set.
#[cfg(any(feature = "batsat", feature = "varisat"))]
const CONSISTENCY: &[u8] = b"partimento consistency";

/// The version of the encoding of checks 1 and 2's result and of the formulas its key holds,
/// which the key holds too. A change to that encoding, or to what `checks::consistency` returns,
/// makes another `BUILD` and so another key, and leaves this version as it is.
#[cfg(any(feature = "batsat", feature = "varisat"))]
const CONSISTENCY_ENCODING: u32 = 1;

/// The first part of the key of the files a section generates.
const RENDER: &[u8] = b"partimento section render";

/// The version of the encoding of a section's generated files, which their key holds. A change to
/// that encoding, or to the files `render::generate` writes, makes another `BUILD` and so another
/// key, and leaves this version as it is.
const RENDER_ENCODING: u32 = 1;

/// The section files whose loads each key holds, by the digest of their loads, so that a `toml`
/// version or feature whose parse changes one of these loads makes another key: a section file
/// that holds a value of each kind TOML has, and files that don't parse, whose findings hold the
/// parser's messages and the lines of its errors.
const PROBES: [(&str, &str); 5] = [
    ("probes/values.toml", PROBE_VALUES),
    ("probes/missing-value.toml", "[section]\nvalue =\n"),
    ("probes/duplicate-key.toml", "[section]\nkey = 1\nkey = 2\n"),
    ("probes/wrong-type.toml", "section = 1\n"),
    ("probes/unknown-key.toml", "other = 1\n"),
];

/// The probe that parses: a `[section]` table that holds a value of each kind TOML has, each at a
/// line of its own, and two blocks, the second without a field. The keys of its inline table
/// aren't in sorted order, so a build of `toml` that keeps a table's keys in the order of the
/// file, as its `preserve_order` feature does, loads it another way.
const PROBE_VALUES: &str = r#"[section]
string = "caf\u00e9 \"quoted\""
literal = 'C:\path'
multiline = """
first
second"""
integer = -42
hex = 0xff
float = 2.5
exponent = 6.02e23
infinity = -inf
nan = nan
negative_zero = -0.0
boolean = true
offset_datetime = 1979-05-27T07:32:00.999999-07:00
local_datetime = 1979-05-27T07:32:00
local_date = 1979-05-27
local_time = 00:32:00.5
array = [1, "two", [3.0, false]]
table = { nested = { list = [] }, key = "value" }

[[requirement]]
id = "EX-0001-001"

[[requirement]]
"#;

/// The key of a section file's load.
pub(crate) fn section_key(file: &str, bytes: &ByteVec) -> Key {
    let bytes = bytes.copy_to_bytes();
    load_key(VERSION, BUILD, &probes(), ENCODING, file, &bytes)
}

fn load_key(
    version: &str,
    build: &str,
    probes: &[u8],
    encoding: u32,
    file: &str,
    bytes: &[u8],
) -> Key {
    let encoding = encoding.to_le_bytes();
    let parts: [&[u8]; 7] = [
        SECTION,
        version.as_bytes(),
        build.as_bytes(),
        probes,
        &encoding,
        file.as_bytes(),
        bytes,
    ];
    key(&parts)
}

/// The digest of the loads of the `PROBES` that this build's code reads, which each key holds:
/// computed for the first key of a run, and kept for the rest of the run.
fn probes() -> [u8; DIGEST] {
    static PROBES_DIGEST: OnceLock<[u8; DIGEST]> = OnceLock::new();
    *PROBES_DIGEST.get_or_init(|| probes_digest(&probe_loads()))
}

/// The load of each of the `PROBES`, in their order, as `encode_section` encodes it.
fn probe_loads() -> Vec<ByteVec> {
    let load = |&(file, text): &(&str, &str)| {
        let bytes = ByteVec::from(text.as_bytes().to_vec());
        let mut findings = Vec::new();
        let section = load_section(file, &bytes, &mut findings);
        encode_section(&findings, section.as_ref())
    };
    PROBES.iter().map(load).collect()
}

/// The SHA-256 of `loads`, each after its length in 8 bytes, as `key` hashes its parts.
fn probes_digest(loads: &[ByteVec]) -> [u8; DIGEST] {
    let loads: Vec<_> = loads.iter().map(|load| load.copy_to_bytes()).collect();
    let parts: Vec<&[u8]> = loads.iter().map(|load| &load[..]).collect();
    key(&parts).0
}

/// The SHA-256 of the parts, each after its length in 8 bytes, so that bytes moved from one part
/// to the next make another key.
fn key(parts: &[&[u8]]) -> Key {
    let mut hasher = sha256::Sha256::default();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    Key(hasher.finish())
}

/// The encoding of a section file's load: the findings its read reports, and its section where
/// the file parses.
pub(crate) fn encode_section(findings: &[Finding], section: Option<&Section>) -> ByteVec {
    let mut writer = Writer::default();
    writer.count(findings.len());
    for finding in findings {
        writer.finding(finding);
    }
    writer.boolean(section.is_some());
    if let Some(section) = section {
        writer.section(section);
    }
    ByteVec::from(seal(writer.bytes))
}

/// The findings and the section that `bytes` encode, where they are a whole encoding whose
/// digest holds.
pub(crate) fn decode_section(bytes: &ByteVec) -> Option<(Vec<Finding>, Option<Section>)> {
    let bytes = bytes.copy_to_bytes();
    let body = unseal(&bytes)?;
    let mut reader = Reader { bytes: body };
    let findings = reader.list(Reader::finding)?;
    let section = if reader.boolean()? {
        Some(reader.section()?)
    } else {
        None
    };
    reader.bytes.is_empty().then_some((findings, section))
}

/// The key of checks 1 and 2's result for `set` under the backend whose type name is `backend`:
/// the backend's type name, the set's formulas in order and its conditions' atoms in order. It
/// holds the backend, since a conflict's minimal subset starts from the backend's core, so another
/// backend can find another subset. It leaves out where each formula and condition comes from,
/// which doesn't change the result.
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub(crate) fn consistency_key(backend: &str, set: &FormulaSet) -> Key {
    consistency_key_of(
        VERSION,
        BUILD,
        CONSISTENCY_ENCODING,
        backend,
        &formulas(set),
    )
}

#[cfg(any(feature = "batsat", feature = "varisat"))]
fn consistency_key_of(
    version: &str,
    build: &str,
    encoding: u32,
    backend: &str,
    formulas: &[u8],
) -> Key {
    let encoding = encoding.to_le_bytes();
    let parts: [&[u8]; 6] = [
        CONSISTENCY,
        version.as_bytes(),
        build.as_bytes(),
        &encoding,
        backend.as_bytes(),
        formulas,
    ];
    key(&parts)
}

/// The formulas of `set`, each in the prefix encoding that `Writer::formula` writes, and the
/// atoms of its conditions, each list after its count.
#[cfg(any(feature = "batsat", feature = "varisat"))]
fn formulas(set: &FormulaSet) -> Vec<u8> {
    let mut writer = Writer::default();
    writer.count(set.formulas.len());
    for entry in &set.formulas {
        writer.formula(&entry.formula);
    }
    writer.count(set.conditions.len());
    for condition in &set.conditions {
        writer.text(&condition.atom);
    }
    writer.bytes
}

/// The encoding of checks 1 and 2's result for a formula set: whether it found a conflict, the
/// indexes of the conflict's formulas where it did, and the indexes of the conditions that can't
/// hold.
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub(crate) fn encode_consistency(found: &Consistency) -> ByteVec {
    let mut writer = Writer::default();
    writer.boolean(found.conflict.is_some());
    if let Some(conflict) = &found.conflict {
        write_indexes(&mut writer, conflict);
    }
    write_indexes(&mut writer, &found.vacuous);
    ByteVec::from(seal(writer.bytes))
}

#[cfg(any(feature = "batsat", feature = "varisat"))]
fn write_indexes(writer: &mut Writer, indexes: &[usize]) {
    writer.count(indexes.len());
    for &index in indexes {
        writer.count(index);
    }
}

/// The result of checks 1 and 2 for `set` that `bytes` encode, where they are a whole encoding
/// whose digest holds, each list of indexes rises, each conflict index is below the count of the
/// set's formulas, each condition index is below the count of its conditions, and a result with a
/// conflict has no condition that can't hold.
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub(crate) fn decode_consistency(bytes: &ByteVec, set: &FormulaSet) -> Option<Consistency> {
    let bytes = bytes.copy_to_bytes();
    let body = unseal(&bytes)?;
    let mut reader = Reader { bytes: body };
    let conflict = if reader.boolean()? {
        Some(reader.list(Reader::count)?)
    } else {
        None
    };
    let vacuous = reader.list(Reader::count)?;
    let conflict_fits = match &conflict {
        Some(conflict) => rise_within(conflict, set.formulas.len()) && vacuous.is_empty(),
        None => true,
    };
    let fits = conflict_fits && rise_within(&vacuous, set.conditions.len());
    (reader.bytes.is_empty() && fits).then_some(Consistency { conflict, vacuous })
}

/// Whether each of `indexes` is above the one before it and below `count`.
#[cfg(any(feature = "batsat", feature = "varisat"))]
fn rise_within(indexes: &[usize], count: usize) -> bool {
    let rising = indexes.windows(2).all(|pair| pair[0] < pair[1]);
    rising && indexes.iter().all(|&index| index < count)
}

/// The key of the files `section` generates: the two paths they go under, and each part of the
/// section that a render reads.
pub(crate) fn render_key(paths: Paths<'_>, section: &Rendered<'_>) -> Key {
    render_key_of(VERSION, BUILD, RENDER_ENCODING, paths, section)
}

fn render_key_of(
    version: &str,
    build: &str,
    encoding: u32,
    paths: Paths<'_>,
    section: &Rendered<'_>,
) -> Key {
    let encoding = encoding.to_le_bytes();
    let count = (section.requirements.len() as u64).to_le_bytes();
    let head: [&[u8]; 12] = [
        RENDER,
        version.as_bytes(),
        build.as_bytes(),
        &encoding,
        paths.rendered.as_bytes(),
        paths.requirements.as_bytes(),
        section.rfc.as_bytes(),
        section.name.as_bytes(),
        section.anchor.as_bytes(),
        section.title.as_bytes(),
        section.prose.as_bytes(),
        &count,
    ];
    // The kinds of citation of each requirement, as one part each: none where spec.toml doesn't
    // state them, and otherwise a marker and the kinds, which hold no space.
    let requires: Vec<String> = section
        .requirements
        .iter()
        .map(|requirement| match requirement.require {
            None => String::new(),
            Some(kinds) => format!("require {}", kinds.join(" ")),
        })
        .collect();
    let mut parts = head.to_vec();
    for (requirement, require) in section.requirements.iter().zip(&requires) {
        parts.push(requirement.id.as_bytes());
        parts.push(requirement.level.as_bytes());
        parts.push(requirement.statement.as_bytes());
        parts.push(require.as_bytes());
    }
    key(&parts)
}

/// The encoding of the files a section generates: each file's path and bytes, in the order of
/// its path, and the identifier of each requirement file among them.
pub(crate) fn encode_render(generated: &Generated) -> ByteVec {
    let mut writer = Writer::default();
    writer.count(generated.tree.files.len());
    for (path, bytes) in &generated.tree.files {
        writer.text(path);
        writer.blob(&bytes.copy_to_bytes());
        let requirement = generated.requirements.get(path);
        writer.boolean(requirement.is_some());
        if let Some(requirement) = requirement {
            writer.text(requirement);
        }
    }
    ByteVec::from(seal(writer.bytes))
}

/// The files that `bytes` encode, where they are a whole encoding whose digest holds.
pub(crate) fn decode_render(bytes: &ByteVec) -> Option<Generated> {
    let bytes = bytes.copy_to_bytes();
    let body = unseal(&bytes)?;
    let mut reader = Reader { bytes: body };
    let mut generated = Generated::default();
    for _ in 0..reader.count()? {
        let path = reader.text()?;
        let file = ByteVec::from(reader.blob()?);
        if reader.boolean()? {
            let requirement = reader.text()?;
            generated.requirements.insert(path.clone(), requirement);
        }
        generated.tree.files.insert(path, file);
    }
    reader.bytes.is_empty().then_some(generated)
}

/// The body followed by its digest.
fn seal(mut body: Vec<u8>) -> Vec<u8> {
    let digest = sha256::digest(&body);
    body.extend_from_slice(&digest);
    body
}

/// The body of `bytes`, where they end with its digest.
fn unseal(bytes: &[u8]) -> Option<&[u8]> {
    let end = bytes.len().checked_sub(DIGEST)?;
    let (body, digest) = bytes.split_at(end);
    (sha256::digest(body).as_slice() == digest).then_some(body)
}

/// An encoding as it is written: each number in little-endian order, each list and text after
/// its length in 8 bytes, and each choice as a byte.
#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn byte(&mut self, byte: u8) {
        self.bytes.push(byte);
    }

    fn boolean(&mut self, value: bool) {
        self.byte(u8::from(value));
    }

    fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, count: usize) {
        self.u64(count as u64);
    }

    fn text(&mut self, text: &str) {
        self.count(text.len());
        self.bytes.extend_from_slice(text.as_bytes());
    }

    /// Bytes after their length in 8 bytes.
    fn blob(&mut self, bytes: &[u8]) {
        self.count(bytes.len());
        self.bytes.extend_from_slice(bytes);
    }

    /// A formula in prefix order: each node a byte of its kind, then an atom's name or the count
    /// of parts of a conjunction, a disjunction or an `exactly_one`, then its parts. The walk
    /// keeps the nodes left to write in a list, so a deeply nested formula doesn't grow the
    /// thread's stack.
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    fn formula(&mut self, formula: &Formula) {
        let mut pending = vec![formula];
        while let Some(formula) = pending.pop() {
            match formula {
                Formula::Atom(name) => {
                    self.byte(0);
                    self.text(name);
                }
                Formula::Not(inner) => {
                    self.byte(1);
                    pending.push(inner);
                }
                Formula::And(parts) => {
                    self.byte(2);
                    self.count(parts.len());
                    pending.extend(parts.iter().rev());
                }
                Formula::Or(parts) => {
                    self.byte(3);
                    self.count(parts.len());
                    pending.extend(parts.iter().rev());
                }
                Formula::ExactlyOne(parts) => {
                    self.byte(6);
                    self.count(parts.len());
                    pending.extend(parts.iter().rev());
                }
                Formula::Implies(a, b) => {
                    self.byte(4);
                    pending.push(b);
                    pending.push(a);
                }
                Formula::Iff(a, b) => {
                    self.byte(5);
                    pending.push(b);
                    pending.push(a);
                }
            }
        }
    }

    fn finding(&mut self, finding: &Finding) {
        let severity = match finding.severity {
            Severity::Error => 0,
            Severity::Warning => 1,
        };
        self.byte(severity);
        self.text(&finding.rule);
        self.text(&finding.file);
        self.u32(finding.line);
        self.boolean(finding.requirement.is_some());
        if let Some(requirement) = &finding.requirement {
            self.text(requirement);
        }
        self.text(&finding.message);
    }

    fn section(&mut self, section: &Section) {
        self.text(&section.file);
        self.u32(section.line);
        self.fields(&section.fields);
        self.blocks(&section.requirements);
        self.blocks(&section.kinds);
        self.count(section.sources.len());
        for source in &section.sources {
            self.source(source);
        }
        self.count(section.retired.len());
        for id in &section.retired {
            self.u32(id.line);
            self.text(&id.value);
        }
    }

    /// A source: each of its four parts after a boolean of whether the source holds it.
    fn source(&mut self, source: &Source) {
        self.optional_text(source.design.as_deref());
        self.boolean(source.version.is_some());
        if let Some(version) = source.version {
            self.u32(version);
        }
        self.optional_text(source.path.as_deref());
        self.optional_text(source.commit.as_deref());
    }

    /// A boolean of whether `text` is there, and then the text where it is.
    fn optional_text(&mut self, text: Option<&str>) {
        self.boolean(text.is_some());
        if let Some(text) = text {
            self.text(text);
        }
    }

    fn blocks(&mut self, blocks: &[Block]) {
        self.count(blocks.len());
        for block in blocks {
            self.u32(block.line);
            self.fields(&block.fields);
        }
    }

    fn fields(&mut self, fields: &[Field]) {
        self.count(fields.len());
        for field in fields {
            self.text(&field.key);
            self.u32(field.line);
            self.value(&field.value);
        }
    }

    /// A value after a byte of its kind; a float as its bits, so that it decodes to the same bits,
    /// and a date-time as its text.
    fn value(&mut self, value: &Value) {
        match value {
            Value::String(text) => {
                self.byte(0);
                self.text(text);
            }
            Value::Integer(integer) => {
                self.byte(1);
                self.bytes.extend_from_slice(&integer.to_le_bytes());
            }
            Value::Float(float) => {
                self.byte(2);
                self.u64(float.to_bits());
            }
            Value::Boolean(boolean) => {
                self.byte(3);
                self.boolean(*boolean);
            }
            Value::Datetime(datetime) => {
                self.byte(4);
                self.text(&datetime.to_string());
            }
            Value::Array(items) => {
                self.byte(5);
                self.count(items.len());
                for item in items {
                    self.value(item);
                }
            }
            Value::Table(table) => {
                self.byte(6);
                self.count(table.len());
                for (key, value) in table {
                    self.text(key);
                    self.value(value);
                }
            }
        }
    }
}

/// An encoding as it is read, from its first byte: each read returns `None` where the bytes
/// left don't hold what it reads.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        if count > self.bytes.len() {
            return None;
        }
        let (taken, rest) = self.bytes.split_at(count);
        self.bytes = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    fn boolean(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.u64()?).ok()
    }

    fn text(&mut self) -> Option<String> {
        let count = self.count()?;
        let bytes = self.take(count)?;
        String::from_utf8(bytes.to_vec()).ok()
    }

    fn blob(&mut self) -> Option<Vec<u8>> {
        let count = self.count()?;
        Some(self.take(count)?.to_vec())
    }

    /// A count, and as many items as it says, each read by `read`.
    fn list<T>(&mut self, mut read: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let count = self.count()?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(read(self)?);
        }
        Some(items)
    }

    fn finding(&mut self) -> Option<Finding> {
        let severity = match self.byte()? {
            0 => Severity::Error,
            1 => Severity::Warning,
            _ => return None,
        };
        let rule = self.text()?;
        let file = self.text()?;
        let line = self.u32()?;
        let requirement = if self.boolean()? {
            Some(self.text()?)
        } else {
            None
        };
        let message = self.text()?;
        Some(Finding {
            severity,
            rule,
            file,
            line,
            requirement,
            message,
        })
    }

    fn section(&mut self) -> Option<Section> {
        let file = self.text()?;
        let line = self.u32()?;
        let mut section = Section::new(file, line);
        section.fields = self.fields()?;
        section.requirements = self.list(Self::block)?;
        section.kinds = self.list(Self::block)?;
        section.sources = self.list(Self::source)?;
        section.retired = self.list(Self::located)?;
        Some(section)
    }

    fn source(&mut self) -> Option<Source> {
        let design = self.optional_text()?;
        let version = if self.boolean()? {
            Some(self.u32()?)
        } else {
            None
        };
        let path = self.optional_text()?;
        let commit = self.optional_text()?;
        Some(Source {
            design,
            version,
            path,
            commit,
        })
    }

    fn optional_text(&mut self) -> Option<Option<String>> {
        if self.boolean()? {
            Some(Some(self.text()?))
        } else {
            Some(None)
        }
    }

    fn located(&mut self) -> Option<Located<String>> {
        let line = self.u32()?;
        let value = self.text()?;
        Some(Located { line, value })
    }

    fn block(&mut self) -> Option<Block> {
        let line = self.u32()?;
        let fields = self.fields()?;
        Some(Block { line, fields })
    }

    fn fields(&mut self) -> Option<Vec<Field>> {
        self.list(Self::field)
    }

    fn field(&mut self) -> Option<Field> {
        let key = self.text()?;
        let line = self.u32()?;
        let value = self.value()?;
        Some(Field::new(key, line, value))
    }

    fn value(&mut self) -> Option<Value> {
        let value = match self.byte()? {
            0 => Value::String(self.text()?),
            1 => Value::Integer(i64::from_le_bytes(self.array()?)),
            2 => Value::Float(f64::from_bits(self.u64()?)),
            3 => Value::Boolean(self.boolean()?),
            4 => Value::Datetime(self.text()?.parse().ok()?),
            5 => Value::Array(self.list(Self::value)?),
            6 => Value::Table(self.list(Self::entry)?.into_iter().collect()),
            _ => return None,
        };
        Some(value)
    }

    fn entry(&mut self) -> Option<(String, Value)> {
        let key = self.text()?;
        let value = self.value()?;
        Some((key, value))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    use crate::logic::{parse, Condition, Entry, Origin};
    use crate::render::{generate, Requirement};

    /// A value of each kind a TOML file holds.
    const VALUES: &str = r#"
string = "caf\u00e9 \"quoted\""
integer = -42
float = 2.5
infinity = -inf
boolean = true
offset_datetime = 1979-05-27T07:32:00.999999-07:00
local_datetime = 1979-05-27T07:32:00
local_date = 1979-05-27
local_time = 00:32:00.5
array = [1, "two", [3.0, false]]
table = { key = "value", nested = { list = [] } }
"#;

    /// A section whose `[section]` table, first block and kind table hold the fields of `values`,
    /// each at a line of its own, and whose second block has no field.
    fn section(values: &str) -> Section {
        let table: toml::Table = toml::from_str(values).expect("the test's values parse");
        let fields = |first: u32| -> Vec<Field> {
            (first..)
                .zip(&table)
                .map(|(line, (key, value))| Field::new(key.clone(), line, value.clone()))
                .collect()
        };
        let mut section = Section::new("rfcs/0001-greetings/01-greeting.toml".to_string(), 1);
        section.fields = fields(2);
        section.requirements = vec![
            Block {
                line: 20,
                fields: fields(21),
            },
            Block {
                line: 40,
                fields: Vec::new(),
            },
        ];
        section.kinds = vec![Block {
            line: 60,
            fields: fields(61),
        }];
        section.sources = vec![
            Source {
                design: Some("designs/greetings".to_string()),
                version: Some(2),
                path: None,
                commit: None,
            },
            Source {
                design: None,
                version: None,
                path: Some("drafts/greetings.md".to_string()),
                commit: Some("0123456789abcdef0123456789abcdef01234567".to_string()),
            },
        ];
        section.retired = vec![
            Located {
                line: 80,
                value: "EX-0001-003".to_string(),
            },
            Located {
                line: 81,
                value: "EX-0001-004".to_string(),
            },
        ];
        section
    }

    fn findings() -> Vec<Finding> {
        vec![
            Finding::error("parse", "rfcs/a.toml", 3, None, "an error"),
            Finding::warning("rule", "rfcs/b.toml", 4, Some("EX-0001-001"), "warned"),
        ]
    }

    fn decode(bytes: Vec<u8>) -> Option<(Vec<Finding>, Option<Section>)> {
        decode_section(&ByteVec::from(bytes))
    }

    #[test]
    fn a_load_decodes_to_the_load_it_encodes() {
        let expected = section(VALUES);
        let artifact = encode_section(&findings(), Some(&expected));
        let decoded = decode_section(&artifact);
        assert_eq!(decoded, Some((findings(), Some(expected))));
    }

    #[test]
    fn a_load_without_a_section_decodes() {
        let artifact = encode_section(&findings(), None);
        assert_eq!(decode_section(&artifact), Some((findings(), None)));
    }

    #[test]
    fn a_float_decodes_to_the_same_bits() {
        let expected = section("nan = nan\nzero = -0.0\n");
        let artifact = encode_section(&[], Some(&expected));
        let (_, decoded) = decode_section(&artifact).expect("the artifact decodes");
        let decoded = decoded.expect("the artifact holds a section");
        let bits = |section: &Section| -> Vec<u64> {
            let values = section.fields.iter().map(|field| &field.value);
            let floats = values.filter_map(Value::as_float);
            floats.map(f64::to_bits).collect()
        };
        assert_eq!(bits(&expected).len(), 2);
        assert_eq!(bits(&decoded), bits(&expected));
    }

    #[test]
    fn a_damaged_artifact_doesnt_decode() {
        let artifact = encode_section(&findings(), Some(&section(VALUES)));
        let bytes = artifact.copy_to_bytes().to_vec();
        for end in 0..bytes.len() {
            assert!(decode(bytes[..end].to_vec()).is_none(), "{end}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(decode(longer).is_none());
        for bit in 0..bytes.len() * 8 {
            let mut flipped = bytes.clone();
            flipped[bit / 8] ^= 1 << (bit % 8);
            assert!(decode(flipped).is_none(), "{bit}");
        }
    }

    #[test]
    fn a_sealed_body_that_isnt_a_whole_load_doesnt_decode() {
        let artifact = encode_section(&findings(), None);
        let bytes = artifact.copy_to_bytes();
        let mut body = bytes[..bytes.len() - DIGEST].to_vec();
        assert!(decode(seal(body.clone())).is_some());
        // The first finding's severity, after the count of the findings, is neither 0 nor 1.
        body[8] = 2;
        assert!(decode(seal(body.clone())).is_none());
        body[8] = 0;
        body.push(0);
        assert!(decode(seal(body)).is_none());
    }

    #[test]
    fn each_input_of_a_key_changes_it() {
        let (file, bytes) = ("rfcs/a.toml", b"id = 1\n".as_slice());
        let digest = probes();
        let key = load_key(VERSION, BUILD, &digest, ENCODING, file, bytes);
        assert_ne!(
            load_key("0.0.0-other", BUILD, &digest, ENCODING, file, bytes),
            key
        );
        assert_ne!(
            load_key(VERSION, "other build", &digest, ENCODING, file, bytes),
            key
        );
        assert_ne!(
            load_key(VERSION, BUILD, &[0; DIGEST], ENCODING, file, bytes),
            key
        );
        assert_ne!(
            load_key(VERSION, BUILD, &digest, ENCODING + 1, file, bytes),
            key
        );
        assert_ne!(
            load_key(VERSION, BUILD, &digest, ENCODING, "rfcs/b.toml", bytes),
            key
        );
        assert_ne!(
            load_key(VERSION, BUILD, &digest, ENCODING, file, b"id = 2\n"),
            key
        );
        let text = ByteVec::from(bytes.to_vec());
        assert_eq!(section_key(file, &text), key);
    }

    #[test]
    fn the_probes_hold_a_value_of_each_kind_and_files_that_dont_parse() {
        let loads = probe_loads();
        let (findings, section) = decode_section(&loads[0]).expect("the load decodes");
        assert!(findings.is_empty(), "{findings:?}");
        let section = section.expect("the first probe parses");
        assert_eq!(section.requirements.len(), 2);
        let values = section.fields.iter().map(|field| &field.value);
        let kinds: BTreeSet<&str> = values.map(Value::type_str).collect();
        let kinds: Vec<&str> = kinds.into_iter().collect();
        assert_eq!(
            kinds.join(" "),
            "array boolean datetime float integer string table"
        );
        // Each other probe's line and a word of its message.
        let expected: [(u32, &str); 4] = [
            (2, "value"),
            (3, "duplicate"),
            (1, "invalid type"),
            (1, "unknown field"),
        ];
        assert_eq!(loads.len(), expected.len() + 1);
        for (load, (line, word)) in loads[1..].iter().zip(expected) {
            let (findings, section) = decode_section(load).expect("the load decodes");
            assert_eq!(section, None);
            assert_eq!(findings.len(), 1, "{findings:?}");
            assert_eq!(findings[0].rule, crate::source::RULE);
            assert_eq!(findings[0].line, line, "{findings:?}");
            assert!(findings[0].message.contains(word), "{findings:?}");
        }
    }

    #[test]
    fn a_change_to_a_probes_load_changes_the_key() {
        let loads = probe_loads();
        assert_eq!(probes_digest(&loads), probes());
        let (file, bytes) = ("rfcs/a.toml", b"id = 1\n".as_slice());
        let key_of = |loads: &[ByteVec]| {
            let digest = probes_digest(loads);
            load_key(VERSION, BUILD, &digest, ENCODING, file, bytes)
        };
        let key = key_of(&loads);
        // A `toml` version that reads the first probe's float as another value.
        let (findings, section) = decode_section(&loads[0]).expect("the load decodes");
        let mut section = section.expect("the first probe parses");
        let fields = &mut section.fields;
        let float = fields.iter_mut().find(|field| field.key == "float");
        float.expect("the first probe holds a float").value = Value::Float(2.25);
        let mut changed = loads.clone();
        changed[0] = encode_section(&findings, Some(&section));
        assert_ne!(key_of(&changed), key);
        // A `toml` version that words the second probe's error another way.
        let (mut findings, section) = decode_section(&loads[1]).expect("the load decodes");
        findings[0].message.push_str(", and more");
        let mut changed = loads.clone();
        changed[1] = encode_section(&findings, section.as_ref());
        assert_ne!(key_of(&changed), key);
    }

    #[test]
    fn the_build_identity_is_a_sha256_in_hex() {
        assert_eq!(BUILD.len(), 64);
        assert!(BUILD.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    fn build_file(path: &str, bytes: &[u8]) -> (String, Vec<u8>) {
        (path.to_string(), bytes.to_vec())
    }

    #[test]
    fn each_file_of_a_build_changes_its_identity() {
        let lib = build_file("src/lib.rs", b"mod a;\n");
        let manifest = build_file("Cargo.toml", b"features = [\"parse\"]\n");
        let lock = build_file("Cargo.lock", b"toml 0.8.0\n");
        let identity = build_identity::identity(&[lib.clone(), manifest.clone(), lock.clone()]);
        let changed = [
            vec![
                build_file("src/lib.rs", b"mod b;\n"),
                manifest.clone(),
                lock.clone(),
            ],
            vec![
                build_file("src/main.rs", b"mod a;\n"),
                manifest.clone(),
                lock.clone(),
            ],
            vec![
                lib.clone(),
                build_file(
                    "Cargo.toml",
                    b"features = [\"parse\", \"preserve_order\"]\n",
                ),
                lock.clone(),
            ],
            vec![
                lib.clone(),
                manifest.clone(),
                build_file("Cargo.lock", b"toml 0.9.0\n"),
            ],
            vec![
                build_file("src/lib.r", b"smod a;\n"),
                manifest.clone(),
                lock,
            ],
            vec![lib, manifest],
        ];
        for files in &changed {
            assert_ne!(build_identity::identity(files), identity, "{files:?}");
        }
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn the_build_identity_is_the_identity_of_the_package_files() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = build_identity::package_files(root).expect("the package's files read");
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert!(paths.contains(&"src/artifact/sha256.rs"), "{paths:?}");
        assert!(paths.ends_with(&["Cargo.toml", "Cargo.lock"]), "{paths:?}");
        assert!(paths[..paths.len() - 2].is_sorted(), "{paths:?}");
        assert_eq!(build_identity::identity(&files), BUILD);
    }

    #[test]
    #[cfg(not(target_family = "wasm"))]
    fn a_missing_lock_is_left_out_and_a_lock_that_doesnt_read_is_an_error() {
        use std::fs;
        let name = format!("partimento-package-files-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("the test makes src/");
        fs::write(root.join("src/lib.rs"), "mod a;\n").expect("the test writes src/lib.rs");
        fs::write(root.join("Cargo.toml"), "[package]\n").expect("the test writes Cargo.toml");
        let files = build_identity::package_files(&root).expect("the package's files read");
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(paths, ["src/lib.rs", "Cargo.toml"]);
        // A read of a directory fails with another error than a missing file's.
        fs::create_dir(root.join("Cargo.lock")).expect("the test makes a directory");
        let read = build_identity::package_files(&root);
        fs::remove_dir_all(&root).expect("the test removes its package");
        assert!(read.is_err(), "{read:?}");
    }

    #[test]
    fn a_part_keeps_its_bytes_apart_from_the_next() {
        let (ab, c) = (b"ab".as_slice(), b"c".as_slice());
        let (a, bc) = (b"a".as_slice(), b"bc".as_slice());
        assert_ne!(key(&[ab, c]), key(&[a, bc]));
    }

    /// A formula set of the formulas `texts` and of a condition for each of `atoms`.
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    fn formula_set(texts: &[&str], atoms: &[&str]) -> FormulaSet {
        let origin = |line: u32| Origin {
            requirement: "EX-0001-001".to_owned(),
            file: "rfcs/a.toml".to_owned(),
            line,
        };
        let formulas = texts
            .iter()
            .map(|text| Entry {
                formula: parse(text).expect("the test's formula parses"),
                origin: origin(1),
                relation: None,
            })
            .collect();
        let conditions = atoms
            .iter()
            .map(|atom| Condition {
                atom: (*atom).to_owned(),
                origin: origin(2),
            })
            .collect();
        FormulaSet {
            atoms: Vec::new(),
            formulas,
            conditions,
        }
    }

    #[cfg(any(feature = "batsat", feature = "varisat"))]
    #[test]
    fn a_formula_encodes_its_shape() {
        fn atom(name: &str) -> Formula {
            Formula::atom(name)
        }
        let shapes = [
            Formula::And(vec![atom("a"), Formula::And(vec![atom("b"), atom("c")])]),
            Formula::And(vec![Formula::And(vec![atom("a"), atom("b")]), atom("c")]),
            Formula::Or(vec![atom("a"), Formula::And(vec![atom("b"), atom("c")])]),
            Formula::ExactlyOne(vec![atom("a"), Formula::And(vec![atom("b"), atom("c")])]),
            atom("a").implies(atom("b")),
            atom("b").implies(atom("a")),
            atom("a").iff(atom("b")),
            atom("a").not(),
            atom("ab"),
            Formula::And(Vec::new()),
            Formula::Or(Vec::new()),
        ];
        let encode = |formula: &Formula| {
            let mut writer = Writer::default();
            writer.formula(formula);
            writer.bytes
        };
        let encodings: BTreeSet<Vec<u8>> = shapes.iter().map(encode).collect();
        assert_eq!(encodings.len(), shapes.len());
    }

    #[cfg(any(feature = "batsat", feature = "varisat"))]
    #[test]
    fn each_input_of_a_consistency_key_changes_it() {
        let set = formula_set(&["a -> b", "!(a & c)"], &["a"]);
        let name = "a backend";
        let key = consistency_key(name, &set);
        let body = formulas(&set);
        assert_eq!(
            consistency_key_of(VERSION, BUILD, CONSISTENCY_ENCODING, name, &body),
            key
        );
        assert_ne!(
            consistency_key_of("0.0.0-other", BUILD, CONSISTENCY_ENCODING, name, &body),
            key
        );
        assert_ne!(
            consistency_key_of(VERSION, "other build", CONSISTENCY_ENCODING, name, &body),
            key
        );
        assert_ne!(
            consistency_key_of(VERSION, BUILD, CONSISTENCY_ENCODING + 1, name, &body),
            key
        );
        assert_ne!(consistency_key("another backend", &set), key);
        let others = [
            formula_set(&["a -> b"], &["a"]),
            formula_set(&["a -> b", "!(a & c)", "c"], &["a"]),
            formula_set(&["!(a & c)", "a -> b"], &["a"]),
            formula_set(&["a -> d", "!(a & c)"], &["a"]),
            formula_set(&["a <-> b", "!(a & c)"], &["a"]),
            formula_set(&["a -> b", "!(a | c)"], &["a"]),
            formula_set(&["a -> b", "!(a & c)"], &["b"]),
            formula_set(&["a -> b", "!(a & c)"], &["a", "a"]),
            formula_set(&["a -> b", "!(a & c)"], &[]),
        ];
        for other in &others {
            assert_ne!(consistency_key(name, other), key, "{other:?}");
        }
        // Where each formula and condition comes from doesn't change the result or the key.
        let mut moved = set.clone();
        moved.formulas[0].origin.line = 9;
        moved.conditions[0].origin.file = "rfcs/b.toml".to_owned();
        assert_eq!(consistency_key(name, &moved), key);
    }

    #[cfg(any(feature = "batsat", feature = "varisat"))]
    #[test]
    fn a_consistency_result_decodes_where_its_indexes_rise_and_fit() {
        let set = formula_set(&["a", "b", "c", "d"], &["a", "b", "c"]);
        let consistent = Consistency {
            conflict: None,
            vacuous: vec![0, 2],
        };
        let conflicting = Consistency {
            conflict: Some(vec![1, 3]),
            vacuous: Vec::new(),
        };
        for found in [&consistent, &conflicting] {
            let artifact = encode_consistency(found);
            assert_eq!(decode_consistency(&artifact, &set).as_ref(), Some(found));
            let bytes = artifact.copy_to_bytes().to_vec();
            for end in 0..bytes.len() {
                let cut = ByteVec::from(bytes[..end].to_vec());
                assert!(decode_consistency(&cut, &set).is_none(), "{end}");
            }
            let mut body = bytes[..bytes.len() - DIGEST].to_vec();
            body.push(0);
            let sealed = ByteVec::from(seal(body));
            assert!(decode_consistency(&sealed, &set).is_none());
        }
        // A condition that can't hold is below the count of the set's conditions, and a
        // conflict's formula is below the count of its formulas.
        let fewer_conditions = formula_set(&["a", "b", "c", "d"], &["a", "b"]);
        let kept = encode_consistency(&consistent);
        assert!(decode_consistency(&kept, &fewer_conditions).is_none());
        let fewer_formulas = formula_set(&["a", "b", "c"], &["a", "b", "c"]);
        let kept = encode_consistency(&conflicting);
        assert!(decode_consistency(&kept, &fewer_formulas).is_none());
        let empty = encode_consistency(&Consistency::default());
        let decoded = decode_consistency(&empty, &FormulaSet::default());
        assert_eq!(decoded, Some(Consistency::default()));
        let wrong = [
            (None, vec![2, 0]),
            (None, vec![1, 1]),
            (None, vec![3]),
            (Some(vec![2, 0]), Vec::new()),
            (Some(vec![1, 1]), Vec::new()),
            (Some(vec![4]), Vec::new()),
            (Some(vec![0]), vec![0]),
        ];
        for (conflict, vacuous) in wrong {
            let found = Consistency { conflict, vacuous };
            let kept = encode_consistency(&found);
            assert!(decode_consistency(&kept, &set).is_none(), "{found:?}");
        }
        // The byte that says whether the result found a conflict is neither 0 nor 1.
        let bytes = encode_consistency(&consistent).copy_to_bytes().to_vec();
        let mut body = bytes[..bytes.len() - DIGEST].to_vec();
        body[0] = 2;
        let sealed = ByteVec::from(seal(body));
        assert!(decode_consistency(&sealed, &set).is_none());
    }

    const PATHS: Paths<'static> = Paths {
        rendered: "rendered",
        requirements: ".duvet/requirements",
    };

    /// One kind of citation, for a requirement whose kinds the key has to tell from none.
    static KINDS: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| vec!["test".to_string()]);

    fn rendered() -> Rendered<'static> {
        Rendered {
            rfc: "0001-greetings",
            name: "01-greeting",
            anchor: "greeting",
            title: "Greeting",
            prose: "A greeting.",
            requirements: vec![
                Requirement {
                    id: "EX-0001-001",
                    level: "MUST",
                    statement: "The program MUST greet.",
                    require: None,
                },
                Requirement {
                    id: "EX-0001-002",
                    level: "SHOULD",
                    statement: "The program SHOULD wave.",
                    require: None,
                },
            ],
        }
    }

    #[test]
    fn a_render_decodes_to_the_files_it_encodes() {
        let generated = generate(PATHS, &[rendered()]);
        assert_eq!(generated.tree.files.len(), 3);
        assert_eq!(generated.requirements.len(), 2);
        let artifact = encode_render(&generated);
        assert_eq!(decode_render(&artifact), Some(generated));
        let bytes = artifact.copy_to_bytes().to_vec();
        for end in 0..bytes.len() {
            let cut = ByteVec::from(bytes[..end].to_vec());
            assert!(decode_render(&cut).is_none(), "{end}");
        }
        let mut body = bytes[..bytes.len() - DIGEST].to_vec();
        body.push(0);
        assert!(decode_render(&ByteVec::from(seal(body))).is_none());
    }

    #[test]
    fn each_input_of_a_render_key_changes_it() {
        let section = rendered();
        let key = render_key(PATHS, &section);
        assert_eq!(
            render_key_of(VERSION, BUILD, RENDER_ENCODING, PATHS, &section),
            key
        );
        assert_ne!(
            render_key_of("0.0.0-other", BUILD, RENDER_ENCODING, PATHS, &section),
            key
        );
        assert_ne!(
            render_key_of(VERSION, "other build", RENDER_ENCODING, PATHS, &section),
            key
        );
        assert_ne!(
            render_key_of(VERSION, BUILD, RENDER_ENCODING + 1, PATHS, &section),
            key
        );
        let docs = Paths {
            rendered: "docs",
            ..PATHS
        };
        assert_ne!(render_key(docs, &section), key);
        let requirements = Paths {
            requirements: "requirements",
            ..PATHS
        };
        assert_ne!(render_key(requirements, &section), key);
        let changes: [fn(&mut Rendered<'static>); 11] = [
            |section| section.rfc = "0002-farewells",
            |section| section.name = "02-greeting",
            |section| section.anchor = "hello",
            |section| section.title = "Hello",
            |section| section.prose = "A hello.",
            |section| section.requirements[0].id = "EX-0001-003",
            |section| section.requirements[0].level = "SHOULD",
            |section| section.requirements[1].statement = "The program SHOULD bow.",
            |section| section.requirements[0].require = Some(&[]),
            |section| section.requirements[1].require = Some(&KINDS[..1]),
            |section| {
                section.requirements.pop();
            },
        ];
        for (index, change) in changes.iter().enumerate() {
            let mut other = rendered();
            change(&mut other);
            assert_ne!(render_key(PATHS, &other), key, "{index}");
        }
    }
}
