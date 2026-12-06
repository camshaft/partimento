//! The set's registry of identifier kinds: the file whose path spec.toml sets as
//! `paths.registry`, which holds one `[[entry]]` table for each format of each kind of
//! self-describing identifier that an RFC of the set specifies. A registry that doesn't hold an
//! entry yet is a file of comment lines alone, and a set whose spec.toml doesn't set
//! `paths.registry` doesn't hold a registry.
//!
//! A section that specifies a kind of self-describing identifier names it in a `[[kind]]` table
//! of its section file, whose `name` is the identifies of the kind's entries and whose `formats`
//! lists the number of each form of the kind's identifier, so the registry holds an entry of each
//! format of each kind table. Each entry's identifies is the name of a kind table, its format is
//! one of that table's formats, and its defined_by names a requirement of the section that holds
//! that table.
//!
//! An entry is of one of two forms. A text entry names the text that begins each identifier of
//! its kind, in its `code`, and the length of the body after it, in its `body_length`. A CID entry
//! names the kind of an identifier that is a CIDv1: the multicodec code of the kind, in its
//! `codec`, and the multihash that the identifier holds, by its name in `multihash` and the bytes
//! of its digest in `digest_length`. An entry that holds `codec`, `multihash` or `digest_length` is
//! a CID entry, and an entry that holds them beside `code` or `body_length` holds the fields of
//! both forms, which the check reports.
//!
//! [`check`] reads one tree's registry against the requirements and the kind tables of its RFCs,
//! and [`kept`] reads a change of the set, from a base tree to a head tree, for an entry it
//! removes or alters.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;

use serde::Deserialize;
use toml::{Spanned, Value};

use crate::config::{CodecRange, Config};
use crate::model::Set;
use crate::{source, ByteVec, Finding, Tree};

/// The rule of a registry that is missing, or whose entry breaks a rule of its fields or doesn't
/// match the kind tables, or that doesn't hold an entry of a format of a kind table.
pub const RULE: &str = "registry";

/// The rule of a change of the set that removes an entry of the registry, or changes its form,
/// the code, identifies, format or body_length of a text entry, or the codec, identifies, format,
/// multihash or digest_length of a CID entry.
pub const KEPT: &str = "registry-kept";

/// The rule of a kind table that breaks a rule of its fields, or whose name an earlier kind table
/// holds.
pub const KIND: &str = "kind";

/// The fields of a kind table: it holds both, and no other.
const KIND_FIELDS: &[&str] = &["name", "formats"];

const KIND_UNKNOWN_MESSAGE: &str = "a kind table holds only name and formats";

/// The fields of a text entry: each text entry holds each of them, and no other.
const TEXT_FIELDS: &[&str] = &["code", "identifies", "format", "body_length", "defined_by"];

/// The fields of a CID entry: each CID entry holds each of them, and no other.
const CID_FIELDS: &[&str] = &[
    "codec",
    "identifies",
    "format",
    "multihash",
    "digest_length",
    "defined_by",
];

/// The fields that a text entry holds and a CID entry doesn't.
const TEXT_ONLY: &[&str] = &["code", "body_length"];

/// The fields that a CID entry holds and a text entry doesn't.
const CID_ONLY: &[&str] = &["codec", "multihash", "digest_length"];

/// The fields that an entry of either form holds.
const COMMON_FIELDS: &[&str] = &["identifies", "format", "defined_by"];

/// The fields of an entry that holds the fields of both forms: those of either form.
const EITHER_FIELDS: &[&str] = &[
    "code",
    "codec",
    "identifies",
    "format",
    "body_length",
    "multihash",
    "digest_length",
    "defined_by",
];

/// The fields of a text entry that a change of the set doesn't alter, beside its code, which is
/// the entry's identity across the change.
const TEXT_KEPT: &[&str] = &["identifies", "format", "body_length"];

/// The fields of a CID entry that a change of the set doesn't alter, beside its codec, which is
/// the entry's identity across the change.
const CID_KEPT: &[&str] = &["identifies", "format", "multihash", "digest_length"];

/// The fields of an entry's body_length: it holds both, and no other.
const LENGTH_FIELDS: &[&str] = &["min", "max"];

const TEXT_UNKNOWN_MESSAGE: &str =
    "a text entry holds only code, identifies, format, body_length and defined_by";

const CID_UNKNOWN_MESSAGE: &str =
    "a CID entry holds only codec, identifies, format, multihash, digest_length and defined_by";

const EITHER_UNKNOWN_MESSAGE: &str = "which neither a text entry nor a CID entry holds";

/// The greatest code that a multicodec varint holds, 2^63 - 1, which is the greatest integer of
/// TOML too, so that each codec of at least 0 that the registry's TOML holds is a code.
const CODEC_MAX: i64 = i64::MAX;

/// The most bytes of an identity digest: the greatest length that one byte of a varint holds.
const IDENTITY_MAX: i64 = 127;

/// The length of a sha2-256 digest, in bytes.
const SHA2_256_LENGTH: i64 = 32;

/// The multihashes that a CID entry names, each by its name and its code in the multicodec table.
const MULTIHASHES: &[(&str, u64)] = &[("identity", 0x00), ("sha2-256", 0x12)];

/// The form of an entry, by the fields it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// An entry that holds none of codec, multihash and digest_length.
    Text,
    /// An entry that holds codec, multihash or digest_length, and neither code nor body_length.
    Cid,
    /// An entry that holds the fields of both forms: code or body_length, and codec, multihash or
    /// digest_length.
    Mixed,
}

impl Form {
    /// The fields that an entry of the form may hold.
    fn fields(self) -> &'static [&'static str] {
        match self {
            Form::Text => TEXT_FIELDS,
            Form::Cid => CID_FIELDS,
            Form::Mixed => EITHER_FIELDS,
        }
    }

    /// The fields that an entry of the form holds each of: those of either form where it holds
    /// both, which doesn't say which of the two it is.
    fn required(self) -> &'static [&'static str] {
        match self {
            Form::Text => TEXT_FIELDS,
            Form::Cid => CID_FIELDS,
            Form::Mixed => COMMON_FIELDS,
        }
    }

    /// The finding of a field that an entry of the form doesn't hold.
    fn unknown(self, key: &str) -> String {
        match self {
            Form::Text => format!("the entry holds `{key}`, and {TEXT_UNKNOWN_MESSAGE}"),
            Form::Cid => format!("the entry holds `{key}`, and {CID_UNKNOWN_MESSAGE}"),
            Form::Mixed => format!("the entry holds `{key}`, {EITHER_UNKNOWN_MESSAGE}"),
        }
    }

    /// The form's name, as a finding names it.
    fn name(self) -> &'static str {
        match self {
            Form::Text => "text entry",
            Form::Cid => "CID entry",
            Form::Mixed => "entry of both forms",
        }
    }
}

/// The identity of an entry across a change of the set: the code of a text entry, or the codec of
/// a CID entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Identity<'a> {
    Code(&'a str),
    Codec(i64),
}

impl fmt::Display for Identity<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Identity::Code(code) => write!(f, "code `{code}`"),
            Identity::Codec(codec) => write!(f, "codec {}", hex(*codec)),
        }
    }
}

/// A code in the hexadecimal form that the multicodec table writes it in, such as `0x300001`, or
/// in decimal where it is less than 0, as TOML writes such an integer.
fn hex(code: i64) -> String {
    if code < 0 {
        code.to_string()
    } else {
        format!("{code:#x}")
    }
}

type RawTable = BTreeMap<Spanned<String>, Spanned<Value>>;

/// The registry as its file holds it. A key other than `entry`, or an `entry` that isn't an
/// array of tables, fails the parse.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    #[serde(default)]
    entry: Vec<Spanned<RawTable>>,
}

/// One entry of the registry.
struct Entry {
    /// The line of its `[[entry]]` header.
    line: u32,
    /// Each field, by its key, with the line of its key.
    fields: BTreeMap<String, (u32, Value)>,
}

impl Entry {
    fn value(&self, key: &str) -> Option<&Value> {
        self.fields.get(key).map(|(_, value)| value)
    }

    /// The line of the field `key`, or of the entry's header where it doesn't hold the field.
    fn line_of(&self, key: &str) -> u32 {
        self.fields.get(key).map_or(self.line, |(line, _)| *line)
    }

    /// The entry's code, where it is a text.
    fn code(&self) -> Option<&str> {
        self.value("code")?.as_str()
    }

    /// The entry's codec, where it is a code: a whole number of at least 0.
    fn codec(&self) -> Option<i64> {
        let codec = self.value("codec")?.as_integer()?;
        (0..=CODEC_MAX).contains(&codec).then_some(codec)
    }

    fn holds(&self, key: &str) -> bool {
        self.fields.contains_key(key)
    }

    /// The entry's form, by the fields it holds.
    fn form(&self) -> Form {
        let text = TEXT_ONLY.iter().any(|key| self.holds(key));
        let cid = CID_ONLY.iter().any(|key| self.holds(key));
        match (text, cid) {
            (_, false) => Form::Text,
            (false, true) => Form::Cid,
            (true, true) => Form::Mixed,
        }
    }

    /// The entry's identity across a change of the set: the code of a text entry, where it is a
    /// text, or the codec of a CID entry, where it is an integer. An entry of both forms doesn't
    /// have one.
    fn identity(&self) -> Option<Identity<'_>> {
        match self.form() {
            Form::Text => self.code().map(Identity::Code),
            Form::Cid => {
                let codec = self.value("codec")?.as_integer()?;
                Some(Identity::Codec(codec))
            }
            Form::Mixed => None,
        }
    }
}

/// Checks the registry that spec.toml locates, where it locates one, against the requirements of
/// the set and the codes that spec.toml's `registry.codecs` sets, adding a finding for each rule
/// the file breaks; checks the fields of each kind table of the set's section files; checks each
/// entry against the kind tables: its identifies is the name of a kind table, its format is one of
/// that table's formats, and its defined_by names a requirement of the section that holds that
/// table; and checks that the registry holds an entry of each format of each kind table, with the
/// table's name as its identifies.
///
/// Where spec.toml doesn't locate a registry, or the file it locates is missing, the set doesn't
/// hold an entry, so each format of each kind table fails. Where the registry isn't UTF-8 or
/// doesn't parse, the check reports that read and returns without the findings of the formats of
/// the kind tables, since it doesn't know which entries the file holds.
pub fn check(tree: &Tree, config: &Config, set: &Set, findings: &mut Vec<Finding>) {
    let tables = kinds(set, findings);
    let Some(file) = config.paths.registry.as_deref() else {
        unregistered(&tables, "spec.toml doesn't set `paths.registry`", findings);
        return;
    };
    let Some(bytes) = tree.files.get(file) else {
        let message = "the registry file that `paths.registry` states is missing";
        findings.push(Finding::error(RULE, file, 1, None, message));
        let reason = format!("the registry file `{file}` that `paths.registry` states is missing");
        unregistered(&tables, &reason, findings);
        return;
    };
    let Some(entries) = read(file, bytes, findings) else {
        return;
    };
    let identifiers = Identifiers::of(set);
    let mut named: BTreeMap<&str, Vec<&Kind>> = BTreeMap::new();
    for table in &tables {
        named.entry(table.name).or_default().push(table);
    }
    let mut codes: BTreeMap<&str, u32> = BTreeMap::new();
    let mut codecs: BTreeMap<i64, u32> = BTreeMap::new();
    let mut kinds: BTreeMap<(&str, i64), u32> = BTreeMap::new();
    for entry in &entries {
        check_entry(file, entry, &identifiers, config.registry.codecs, findings);
        check_kind(file, entry, &identifiers, &named, findings);
        if let Some(code) = entry.code() {
            match codes.get(code) {
                Some(first) => {
                    let at = entry.line_of("code");
                    let message =
                        format!("the code `{code}` is the code of the entry at line {first} too");
                    findings.push(Finding::error(RULE, file, at, None, message));
                }
                None => {
                    codes.insert(code, entry.line);
                }
            }
        }
        // A codec that isn't a code gets a finding of its own, so the check compares codes alone.
        if let Some(codec) = entry.codec() {
            match codecs.get(&codec) {
                Some(first) => {
                    let at = entry.line_of("codec");
                    let codec = hex(codec);
                    let message =
                        format!("the codec {codec} is the codec of the entry at line {first} too");
                    findings.push(Finding::error(RULE, file, at, None, message));
                }
                None => {
                    codecs.insert(codec, entry.line);
                }
            }
        }
        // A format that isn't a whole number gets a finding of its own, so the check compares
        // whole numbers alone.
        let identifies = entry.value("identifies").and_then(Value::as_str);
        let format = entry.value("format").and_then(Value::as_integer);
        if let (Some(identifies), Some(format)) = (identifies, format) {
            let kind = (identifies, format);
            match kinds.get(&kind) {
                Some(first) => {
                    let message =
                        format!("the entry at line {first} holds the same identifies and format");
                    findings.push(Finding::error(RULE, file, entry.line, None, message));
                }
                None => {
                    kinds.insert(kind, entry.line);
                }
            }
        }
    }
    for table in &tables {
        let name = table.name;
        for &format in &table.formats {
            if kinds.contains_key(&(name, format)) {
                continue;
            }
            let message = format!(
                "the kind `{name}` has format {format}, and the registry `{file}` doesn't hold \
                 an entry of identifies `{name}` and format {format}"
            );
            findings.push(Finding::error(RULE, table.file, table.line, None, message));
        }
    }
}

/// Adds a finding at each format of each kind table, for a set that doesn't hold a registry entry
/// since `reason` holds.
fn unregistered(tables: &[Kind], reason: &str, findings: &mut Vec<Finding>) {
    for table in tables {
        let name = table.name;
        for format in &table.formats {
            let message = format!(
                "the kind `{name}` has format {format}, and {reason}, so the set doesn't hold a \
                 registry entry of it"
            );
            findings.push(Finding::error(RULE, table.file, table.line, None, message));
        }
    }
}

/// Each entry of the registry of `base` that the registry of `head` removes, or whose form it
/// changes, or whose identifies, format or body_length it changes, for a text entry, or whose
/// identifies, format, multihash or digest_length it changes, for a CID entry, as a finding of the
/// head's side, with its file's path after `head:`. A text entry is the same in both trees where
/// both hold a text entry of its code, and a CID entry where both hold a CID entry of its codec, so
/// a change of its code or its codec removes it. An entry whose code or codec the head doesn't
/// hold changes its form where the head holds an entry of the other form, with a code or a codec,
/// whose identifies and format are the entry's. Where the head's registry isn't UTF-8 or doesn't
/// parse, the answer is the findings of that read, with the file's path after `head:`, since the
/// head doesn't show that it keeps any entry. A base registry that isn't UTF-8 or doesn't parse
/// isn't compared: the check of the base tree reports it, as it reports an entry of both forms,
/// which isn't compared either.
pub(crate) fn kept(base: (&Tree, &Config), head: (&Tree, &Config)) -> Vec<Finding> {
    let Some(base_file) = base.1.paths.registry.as_deref() else {
        return Vec::new();
    };
    let Some(bytes) = base.0.files.get(base_file) else {
        return Vec::new();
    };
    let Some(before) = read(base_file, bytes, &mut Vec::new()) else {
        return Vec::new();
    };
    let head_file = head.1.paths.registry.as_deref();
    let after = match head_file.and_then(|file| Some((file, head.0.files.get(file)?))) {
        Some((file, bytes)) => {
            let mut unread = Vec::new();
            match read(file, bytes, &mut unread) {
                Some(after) => after,
                None => {
                    for finding in &mut unread {
                        finding.file = format!("head:{}", finding.file);
                    }
                    return unread;
                }
            }
        }
        None => Vec::new(),
    };
    let by_identity: BTreeMap<Identity, &Entry> = after
        .iter()
        .filter_map(|entry| Some((entry.identity()?, entry)))
        .collect();
    let file = format!("head:{}", head_file.unwrap_or(base_file));
    let mut findings = Vec::new();
    for entry in &before {
        let Some(identity) = entry.identity() else {
            continue;
        };
        let form = entry.form();
        if let Some(other) = by_identity.get(&identity) {
            let kept = if form == Form::Cid {
                CID_KEPT
            } else {
                TEXT_KEPT
            };
            for key in kept {
                if entry.value(key) != other.value(key) {
                    let message = format!(
                        "the entry of {identity} changes its {key}, which a change of the set \
                         doesn't change"
                    );
                    let at = other.line_of(key);
                    findings.push(Finding::error(KEPT, &file, at, None, message));
                }
            }
            continue;
        }
        // An entry of the head of the other form, with an identity, whose identifies and format
        // are the entry's: the entry changes its form, and doesn't only leave the registry.
        let moved = after.iter().find_map(|other| {
            let other_identity = other.identity()?;
            let same = other.form() != form
                && other.value("identifies") == entry.value("identifies")
                && other.value("format") == entry.value("format");
            same.then_some((other, other_identity))
        });
        let finding = match moved {
            Some((other, other_identity)) => {
                let name = other.form().name();
                let message = format!(
                    "the entry of {identity} becomes the {name} of {other_identity}, and a change \
                     of the set doesn't change an entry's form"
                );
                Finding::error(KEPT, &file, other.line, None, message)
            }
            None => {
                let line = entry.line;
                let message = format!(
                    "the change removes the entry of {identity}, which the base holds at line \
                     {line}"
                );
                Finding::error(KEPT, &file, 1, None, message)
            }
        };
        findings.push(finding);
    }
    findings.sort_by(|a, b| crate::order(a).cmp(&crate::order(b)));
    findings
}

/// The registry's entries, in the order of the file, or `None` where the file isn't UTF-8 or
/// doesn't parse, with the finding that says why.
fn read(file: &str, bytes: &ByteVec, findings: &mut Vec<Finding>) -> Option<Vec<Entry>> {
    let text = source::text(file, bytes, findings)?;
    let raw: RawRegistry = source::parse(file, &text, findings)?;
    let lines = source::Lines::new(text.as_bytes());
    let line = |span: Range<usize>| lines.line(span.start);
    let entries = raw.entry.into_iter().map(|table| {
        let header = line(table.span());
        let fields = table.into_inner().into_iter().map(|(key, value)| {
            let at = line(key.span());
            (key.into_inner(), (at, value.into_inner()))
        });
        Entry {
            line: header,
            fields: fields.collect(),
        }
    });
    Some(entries.collect())
}

/// The identifiers of the set that a `defined_by` reads: each requirement's of a written RFC,
/// with the section file that holds it, and each that an RFC retires, which a `defined_by`
/// doesn't name.
struct Identifiers<'a> {
    held: BTreeSet<&'a str>,
    /// The path of each section file that holds a requirement, by the requirement's identifier.
    sections: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// The file and the line that list each retired identifier, the first in the order of
    /// `Rfc::retired` where two files list it.
    retired: BTreeMap<&'a str, (&'a str, u32)>,
}

impl<'a> Identifiers<'a> {
    fn of(set: &'a Set) -> Identifiers<'a> {
        let mut held = BTreeSet::new();
        let mut sections: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for section in set.rfcs.iter().flat_map(|rfc| &rfc.sections) {
            let file = section.file.as_str();
            let blocks = section.requirements.iter();
            for id in blocks.filter_map(|block| block.text("id")) {
                held.insert(id);
                sections.entry(id).or_default().insert(file);
            }
        }
        let mut retired = BTreeMap::new();
        for (file, id) in set.rfcs.iter().flat_map(|rfc| rfc.retired()) {
            retired.entry(id.value.as_str()).or_insert((file, id.line));
        }
        Identifiers {
            held,
            sections,
            retired,
        }
    }

    /// Whether the section file `file` holds the requirement `id`.
    fn in_section(&self, id: &str, file: &str) -> bool {
        let files = self.sections.get(id);
        files.is_some_and(|files| files.contains(file))
    }
}

/// One kind table of a section file whose name is a text: a kind of self-describing identifier
/// that the section specifies, which a registry entry's identifies names.
struct Kind<'a> {
    /// The section file that holds the table.
    file: &'a str,
    /// The line of its `formats`, or of its `[[kind]]` header where it doesn't hold `formats`.
    line: u32,
    name: &'a str,
    /// Each number of its formats that is a whole number of at least 1, once, in the order of
    /// the list.
    formats: Vec<i64>,
}

/// The kind tables of the set's section files whose name is a text, in the order of the files,
/// adding a finding with the rule `kind` for each rule a kind table breaks: a field other than
/// name and formats, or a missing one; a name that isn't a text, or that an earlier kind table
/// holds; and formats that aren't a list of one or more whole numbers of at least 1, or that hold
/// one number twice. A kind table whose name an earlier one holds stays in the list, so that the
/// check of the registry reads each of its formats too.
fn kinds<'a>(set: &'a Set, findings: &mut Vec<Finding>) -> Vec<Kind<'a>> {
    let mut tables: Vec<Kind<'a>> = Vec::new();
    let mut names: BTreeMap<&str, (&str, u32)> = BTreeMap::new();
    for section in set.rfcs.iter().flat_map(|rfc| &rfc.sections) {
        let file = section.file.as_str();
        for table in &section.kinds {
            let mut error = |line: u32, message: String| {
                findings.push(Finding::error(KIND, file, line, None, message));
            };
            for field in &table.fields {
                if !KIND_FIELDS.contains(&field.key.as_str()) {
                    let key = &field.key;
                    error(
                        field.line,
                        format!("the kind table holds `{key}`, and {KIND_UNKNOWN_MESSAGE}"),
                    );
                }
            }
            for key in KIND_FIELDS {
                if table.field(key).is_none() {
                    error(table.line, format!("the kind table doesn't hold `{key}`"));
                }
            }
            let formats = table.field("formats").map(|field| {
                let (formats, problems) = formats_of(&field.value);
                for message in problems {
                    error(field.line, message);
                }
                (field.line, formats)
            });
            let Some(field) = table.field("name") else {
                continue;
            };
            let Some(name) = field.value.as_str() else {
                let kind = kind(&field.value);
                error(field.line, format!("name is {kind}, which isn't a text"));
                continue;
            };
            match names.get(name) {
                Some((first, line)) => {
                    let message =
                        format!("the kind table at {first}:{line} holds the name `{name}` too");
                    error(field.line, message);
                }
                None => {
                    names.insert(name, (file, table.line));
                }
            }
            let (line, formats) = formats.unwrap_or((table.line, Vec::new()));
            tables.push(Kind {
                file,
                line,
                name,
                formats,
            });
        }
    }
    tables
}

/// The formats of a kind table that are whole numbers of at least 1, once each, and what its
/// `formats` breaks: it is a list of one or more whole numbers of at least 1, none of them twice.
fn formats_of(value: &Value) -> (Vec<i64>, Vec<String>) {
    let Some(items) = value.as_array() else {
        let kind = kind(value);
        let message = format!("formats is {kind}, which isn't a list of whole numbers");
        return (Vec::new(), vec![message]);
    };
    if items.is_empty() {
        let message = "formats is an empty list, and a kind has one or more formats".to_string();
        return (Vec::new(), vec![message]);
    }
    let mut formats = Vec::new();
    let mut problems = Vec::new();
    for item in items {
        let problem = match item.as_integer() {
            Some(format) if formats.contains(&format) => format!("formats holds {format} twice"),
            Some(format) if format >= 1 => {
                formats.push(format);
                continue;
            }
            Some(format) => format!("formats holds {format}, which is less than 1"),
            None => format!("formats holds {}, which isn't a whole number", kind(item)),
        };
        problems.push(problem);
    }
    (formats, problems)
}

/// Checks one entry's fields: each field of its form and no other, and the value of each. An entry
/// that holds the fields of both forms gets a finding that names them, a finding of each field
/// that neither form holds, and a finding of each of identifies, format and defined_by that it
/// doesn't hold, and not of a missing field of one form alone, since it doesn't show which of the
/// two forms it is. Where `codecs` holds, an entry's codec is one of its codes.
fn check_entry(
    file: &str,
    entry: &Entry,
    ids: &Identifiers,
    codecs: Option<CodecRange>,
    findings: &mut Vec<Finding>,
) {
    let mut error = |line: u32, message: String| {
        findings.push(Finding::error(RULE, file, line, None, message));
    };
    let form = entry.form();
    if form == Form::Mixed {
        let held = |keys: &[&str]| {
            let held = keys.iter().filter(|key| entry.holds(key));
            listed(
                &held.map(|key| format!("`{key}`")).collect::<Vec<_>>(),
                "and",
            )
        };
        let (text, cid) = (held(TEXT_ONLY), held(CID_ONLY));
        let message = format!(
            "the entry holds {text}, of a text entry, and {cid}, of a CID entry, and an entry is \
             one or the other"
        );
        error(entry.line, message);
    }
    for (key, (line, _)) in &entry.fields {
        if !form.fields().contains(&key.as_str()) {
            error(*line, form.unknown(key));
        }
    }
    for key in form.required() {
        if !entry.holds(key) {
            error(entry.line, format!("the entry doesn't hold `{key}`"));
        }
    }
    for (key, (line, value)) in &entry.fields {
        let problems = match key.as_str() {
            "code" => code_problem(value).into_iter().collect(),
            "identifies" => identifies_problem(value).into_iter().collect(),
            "format" => format_problem(value).into_iter().collect(),
            "defined_by" => defined_by_problem(value, ids).into_iter().collect(),
            "body_length" => body_length_problems(value),
            "codec" => codec_problem(value, codecs).into_iter().collect(),
            "multihash" => multihash_problem(value).into_iter().collect(),
            "digest_length" => {
                let multihash = entry.value("multihash");
                digest_length_problem(value, multihash)
                    .into_iter()
                    .collect()
            }
            _ => Vec::new(),
        };
        for message in problems {
            error(*line, message);
        }
    }
}

/// The items of a list as a finding states them, with `conjunction` before the last: `a`,
/// `a and b`, or `a, b and c`.
fn listed(items: &[String], conjunction: &str) -> String {
    match items {
        [rest @ .., last] if !rest.is_empty() => {
            format!("{} {conjunction} {last}", rest.join(", "))
        }
        _ => items.concat(),
    }
}

/// Checks one entry against the kind tables of the set, by their names: its identifies is the
/// name of a kind table, its format is one of that table's formats, and its defined_by names a
/// requirement of the section file that holds that table. Where two kind tables hold the name,
/// which the rule `kind` reports, a format or a defined_by of either table passes. A field whose
/// own form breaks a rule has the finding of [`check_entry`], so this check doesn't compare it,
/// and it doesn't compare the format or the defined_by of an entry whose identifies isn't the name
/// of a kind table.
fn check_kind(
    file: &str,
    entry: &Entry,
    ids: &Identifiers,
    named: &BTreeMap<&str, Vec<&Kind>>,
    findings: &mut Vec<Finding>,
) {
    let identifies = entry.value("identifies");
    let Some(identifies) = identifies.and_then(Value::as_str) else {
        return;
    };
    if identifies.trim().is_empty() {
        return;
    }
    let mut error = |key: &str, message: String| {
        findings.push(Finding::error(
            RULE,
            file,
            entry.line_of(key),
            None,
            message,
        ));
    };
    let Some(tables) = named.get(identifies) else {
        let message = format!("identifies is `{identifies}`, which isn't a kind table's name");
        error("identifies", message);
        return;
    };
    let format = entry.value("format").and_then(Value::as_integer);
    if let Some(format) = format.filter(|format| *format >= 1) {
        let listed = tables.iter().any(|table| table.formats.contains(&format));
        if !listed {
            let message = format!(
                "format is {format}, which isn't one of the formats of the kind `{identifies}`"
            );
            error("format", message);
        }
    }
    let defined_by = entry.value("defined_by");
    let id = defined_by.filter(|value| defined_by_problem(value, ids).is_none());
    if let Some(id) = id.and_then(Value::as_str) {
        let held = tables.iter().any(|table| ids.in_section(id, table.file));
        if !held {
            let section = tables[0].file;
            let message = format!(
                "defined_by is `{id}`, which isn't a requirement of `{section}`, the section file \
                 of the kind `{identifies}`"
            );
            error("defined_by", message);
        }
    }
}

fn code_problem(value: &Value) -> Option<String> {
    let kind = kind(value);
    (!value.is_str()).then(|| format!("code is {kind}, which isn't a text"))
}

fn identifies_problem(value: &Value) -> Option<String> {
    match value.as_str() {
        Some(text) if text.trim().is_empty() => {
            Some("identifies is blank, which doesn't state a kind of record".to_string())
        }
        Some(_) => None,
        None => {
            let kind = kind(value);
            Some(format!(
                "identifies is {kind}, which isn't a text that states a kind of record"
            ))
        }
    }
}

fn format_problem(value: &Value) -> Option<String> {
    let found = match value.as_integer() {
        Some(format) if format >= 1 => return None,
        Some(format) => format.to_string(),
        None => kind(value).to_string(),
    };
    Some(format!(
        "format is {found}, which isn't a whole number of at least 1"
    ))
}

/// What a codec breaks: it is a whole number of at least 0, which a multicodec varint holds, and
/// one of the codes of `codecs`, where spec.toml sets them.
fn codec_problem(value: &Value, codecs: Option<CodecRange>) -> Option<String> {
    let codec = match value.as_integer() {
        Some(codec) if (0..=CODEC_MAX).contains(&codec) => codec,
        found => {
            let found = found.map_or_else(|| kind(value).to_string(), |codec| codec.to_string());
            return Some(format!(
                "codec is {found}, which isn't a whole number of at least 0"
            ));
        }
    };
    let range = codecs?;
    let code = u64::try_from(codec).ok()?;
    (!range.contains(code)).then(|| {
        let (codec, min, max) = (hex(codec), range.min, range.max);
        format!(
            "codec is {codec}, which isn't one of the codes that spec.toml's `registry.codecs` \
             sets, {min:#x} to {max:#x}"
        )
    })
}

/// What a multihash breaks: it is the name of a multihash of [`MULTIHASHES`].
fn multihash_problem(value: &Value) -> Option<String> {
    let Some(name) = value.as_str() else {
        let kind = kind(value);
        return Some(format!(
            "multihash is {kind}, which isn't the name of a multihash"
        ));
    };
    if MULTIHASHES.iter().any(|(known, _)| *known == name) {
        return None;
    }
    let known: Vec<String> = MULTIHASHES
        .iter()
        .map(|(known, code)| format!("`{known}` ({code:#04x})"))
        .collect();
    let known = listed(&known, "or");
    Some(format!("multihash is `{name}`, which isn't {known}"))
}

/// What a digest_length breaks: it is a whole number of at least 1, 32 where the multihash is
/// sha2-256, and at most 127 where it is identity, so that the length is one byte of its varint.
fn digest_length_problem(value: &Value, multihash: Option<&Value>) -> Option<String> {
    let length = match value.as_integer() {
        Some(length) if length >= 1 => length,
        found => {
            let found = found.map_or_else(|| kind(value).to_string(), |length| length.to_string());
            return Some(format!(
                "digest_length is {found}, which isn't a whole number of at least 1"
            ));
        }
    };
    match multihash.and_then(Value::as_str) {
        Some("sha2-256") if length != SHA2_256_LENGTH => Some(format!(
            "digest_length is {length}, which isn't {SHA2_256_LENGTH}, the length of a sha2-256 \
             digest"
        )),
        Some("identity") if length > IDENTITY_MAX => Some(format!(
            "digest_length is {length}, which is greater than {IDENTITY_MAX}, the longest identity \
             digest whose length is one byte of its varint"
        )),
        _ => None,
    }
}

fn defined_by_problem(value: &Value, ids: &Identifiers) -> Option<String> {
    let Some(id) = value.as_str() else {
        let kind = kind(value);
        return Some(format!(
            "defined_by is {kind}, which isn't the identifier of a requirement"
        ));
    };
    if let Some((file, line)) = ids.retired.get(id) {
        Some(format!(
            "defined_by is `{id}`, which is retired at {file}:{line}"
        ))
    } else if !ids.held.contains(id) {
        Some(format!(
            "defined_by is `{id}`, which no requirement of a written RFC holds"
        ))
    } else {
        None
    }
}

/// What body_length breaks: it is a table that holds min and max alone, each a whole number,
/// min at least 1 and not greater than max.
fn body_length_problems(value: &Value) -> Vec<String> {
    let Some(table) = value.as_table() else {
        let kind = kind(value);
        return vec![format!(
            "body_length is {kind}, which isn't a table of min and max"
        )];
    };
    let mut problems = Vec::new();
    for key in table.keys() {
        if !LENGTH_FIELDS.contains(&key.as_str()) {
            problems.push(format!(
                "body_length holds `{key}`, and it holds only min and max"
            ));
        }
    }
    let mut ends = Vec::new();
    for key in LENGTH_FIELDS {
        match table.get(*key).map(|end| (end, end.as_integer())) {
            None => problems.push(format!("body_length doesn't hold `{key}`")),
            Some((_, Some(end))) => ends.push(end),
            Some((end, None)) => {
                let kind = kind(end);
                problems.push(format!(
                    "body_length's {key} is {kind}, which isn't a whole number"
                ));
            }
        }
    }
    if let Some(min) = table.get("min").and_then(Value::as_integer) {
        if min < 1 {
            problems.push(format!("body_length's min is {min}, which is less than 1"));
        }
    }
    if let &[min, max] = ends.as_slice() {
        if min > max {
            problems.push(format!(
                "body_length's min, {min}, is greater than its max, {max}"
            ));
        }
    }
    problems
}

/// The kind of a value, as a message names it.
fn kind(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "a text",
        Value::Integer(_) => "an integer",
        Value::Float(_) => "a float",
        Value::Boolean(_) => "a boolean",
        Value::Datetime(_) => "a date-time",
        Value::Array(_) => "an array",
        Value::Table(_) => "a table",
    }
}
