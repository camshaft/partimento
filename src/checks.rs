//! Checks 1 to 5 of a specification's requirements.
//!
//! Check 1, that the formulas of the set hold together, and check 2, that each condition of a
//! requirement can hold while they do, are legacy opt-in SAT checks. Ordinary checks validate
//! the requirements without solving them: each relation's target, the boundary between systems, cycles of
//! `implies` and `refines`, cycles of `supersedes`, a required requirement whose relations lead
//! to a forbidden one, and the bounds of each parameter. The composition, `logic` and `params`
//! fields are checked as the formula set is built.

use std::collections::{BTreeMap, BTreeSet};

use toml::Value;

use crate::config::Config;
#[cfg(any(feature = "batsat", feature = "varisat"))]
use crate::logic::Encoding;
use crate::logic::{parse, Atom, Condition, Entry, Formula, FormulaSet, Origin, Relation};
use crate::model::{Block, Field, Set};
use crate::rules::{parse_identifier, RELATION_UNRESOLVED};
#[cfg(any(feature = "batsat", feature = "varisat"))]
use crate::solver::{Answer, Backend, Lit};
use crate::Finding;
#[cfg(any(feature = "batsat", feature = "varisat"))]
use crate::{artifact, Cache, NoCache};

/// A minimal set of formulas that can't hold together (check 1).
pub const UNSATISFIABLE: &str = "unsatisfiable";
/// A condition that can't be true while the rest of the set holds (check 2).
pub const CONDITION_VACUOUS: &str = "condition-vacuous";
/// A relation, a part, a condition or a formula's atom that crosses from one system to another.
pub const SYSTEM_BOUNDARY: &str = "system-boundary";
/// A relation that doesn't hold a `kind` and a `target`, or whose kind isn't one, and each
/// requirement of a cycle of `supersedes` relations.
pub const RELATION: &str = "relation";
/// A relation's target, a part, a condition or a formula's atom that doesn't resolve.
pub const RELATION_TARGET: &str = "relation-target";
/// `implies` and `refines` relations that form a cycle.
pub const RELATION_CYCLE: &str = "relation-cycle";
/// A requirement required at the first level whose relations lead to one forbidden at it.
pub const POLARITY_CONFLICT: &str = "polarity-conflict";
/// A `compose` that doesn't match its `parts`.
pub const COMPOSITION: &str = "composition";
/// A `logic` formula that doesn't follow the grammar.
pub const LOGIC: &str = "logic";
/// A parameter that doesn't hold its fields, that holds a bound beside a source, whose type,
/// unit, value or source doesn't fit, or whose bounds contradict each other.
pub const PARAMETER: &str = "parameter";

const RELATION_KINDS: &[&str] = &[
    "depends_on",
    "implies",
    "refines",
    "conflicts_with",
    "supersedes",
];
const BOUNDS: &[&str] = &["min", "max", "exact"];
const TYPES: &[&str] = &["count", "duration", "size", "rate", "fraction"];
const FIELDS_MESSAGE: &str = concat!(
    "a parameter holds `name`, `type`, and either `bound` (`min`, `max` or `exact`) with ",
    "`value`, or `source`",
);
const TYPE_MESSAGE: &str =
    "a parameter's `type` is `count`, `duration`, `size`, `rate` or `fraction`";

/// Adds a finding for each of checks 1 to 5 that the set breaks, solving with a backend of type
/// `B`, and returns the formula set checks 1 and 2 read, with each of its atoms.
#[cfg(any(feature = "batsat", feature = "varisat"))]
#[deprecated(note = "use solver-free checks and verify requirements in external proofs")]
pub fn check<B: Backend + Default>(
    config: &Config,
    set: &Set,
    findings: &mut Vec<Finding>,
) -> FormulaSet {
    check_cached::<B, _>(config, set, &NoCache, findings)
}

/// Adds a finding for each of checks 1 to 5 that the set breaks, as the legacy check does, reading the
/// result of checks 1 and 2 from `cache` where it keeps one for the set's formulas, and returns
/// the formula set checks 1 and 2 read, with each of its atoms.
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub(crate) fn check_cached<B: Backend + Default, C: Cache>(
    config: &Config,
    set: &Set,
    cache: &C,
    findings: &mut Vec<Finding>,
) -> FormulaSet {
    build_with(config, set, findings, |cx| cx.solve::<B, _>(cache))
}

/// Validates the set and builds its formulas without solving them.
pub(crate) fn build(config: &Config, set: &Set, findings: &mut Vec<Finding>) -> FormulaSet {
    build_with(config, set, findings, |_| {})
}

fn build_with(
    config: &Config,
    set: &Set,
    findings: &mut Vec<Finding>,
    check: impl FnOnce(&mut Context<'_>),
) -> FormulaSet {
    let mut cx = Context::new(config, set);
    cx.supersede();
    cx.compositions();
    for index in 0..cx.requirements.len() {
        let requirement = cx.requirements[index];
        let held = cx.held.get(requirement.id) == Some(&index);
        // A requirement that a `supersedes` relation retires isn't built, so none of its
        // fields reaches a check.
        if held && !cx.superseded.contains(requirement.id) {
            cx.build(requirement);
        }
    }
    cx.cycles();
    cx.polarity();
    check(&mut cx);
    findings.append(&mut cx.found);
    cx.atoms();
    cx.set
}

/// One requirement of the set, where its block holds an identifier.
#[derive(Clone, Copy)]
struct Requirement<'a> {
    id: &'a str,
    /// The number of the RFC whose directory holds it.
    rfc: u32,
    file: &'a str,
    /// The line of its `id`.
    line: u32,
    block: &'a Block,
}

/// A parameter's bound, and where it is stated.
#[derive(Clone, Copy)]
struct Bound<'a> {
    value: f64,
    file: &'a str,
    line: u32,
}

/// What a parameter states of its value: a bound on the `value` it holds, or the `source` its
/// value comes from.
enum Stated<'a> {
    Bound(&'a str),
    Source(&'a str),
}

/// The bounds of one parameter across the set: the tightest minimum and maximum, and the first
/// exact value.
#[derive(Default)]
struct Interval<'a> {
    min: Option<Bound<'a>>,
    max: Option<Bound<'a>>,
    exact: Option<Bound<'a>>,
}

struct Context<'a> {
    config: &'a Config,
    requirements: Vec<Requirement<'a>>,
    /// The first requirement that holds each identifier, by its index.
    held: BTreeMap<&'a str, usize>,
    /// Where each identifier is retired.
    retired: BTreeMap<&'a str, (&'a str, u32)>,
    /// The RFCs that the index plans: those it lists without a directory in the set.
    planned: BTreeSet<u32>,
    /// The requirements that a composition holds as its parts, or as its exception.
    parts: BTreeSet<&'a str>,
    /// The requirements of the set that a `supersedes` relation retires.
    superseded: BTreeSet<&'a str>,
    /// The `implies` and `refines` relations, from requirement to target.
    cycle: BTreeMap<&'a str, BTreeSet<&'a str>>,
    /// The `depends_on`, `implies` and `refines` relations, from requirement to target.
    leads: BTreeMap<&'a str, BTreeSet<&'a str>>,
    bounds: BTreeMap<&'a str, Interval<'a>>,
    /// The type of each parameter, by its name, with the file and the line that first state it.
    kinds: BTreeMap<&'a str, (&'a str, &'a str, u32)>,
    /// The names of the parameters that a contract's RFC states.
    contract_params: BTreeSet<&'a str>,
    /// Whether the requirement being built is at the permissive level.
    permissive: bool,
    /// The index in `set` of each composed `exactly_one`'s exclusion, with the index of the same
    /// composition's `R <-> (P1 | ... | Pn)`.
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    exclusions: BTreeMap<usize, usize>,
    set: FormulaSet,
    found: Vec<Finding>,
}

impl<'a> Context<'a> {
    fn new(config: &'a Config, set: &'a Set) -> Self {
        let mut cx = Context {
            config,
            requirements: Vec::new(),
            held: BTreeMap::new(),
            retired: BTreeMap::new(),
            planned: BTreeSet::new(),
            parts: BTreeSet::new(),
            superseded: BTreeSet::new(),
            cycle: BTreeMap::new(),
            leads: BTreeMap::new(),
            bounds: BTreeMap::new(),
            kinds: BTreeMap::new(),
            contract_params: BTreeSet::new(),
            permissive: false,
            #[cfg(any(feature = "batsat", feature = "varisat"))]
            exclusions: BTreeMap::new(),
            set: FormulaSet::default(),
            found: Vec::new(),
        };
        if let Some(index) = &set.index {
            let written: BTreeSet<u32> = set.rfcs.iter().map(|rfc| rfc.number).collect();
            for entry in &index.rfc {
                if !written.contains(&entry.number) {
                    cx.planned.insert(entry.number);
                }
            }
        }
        for rfc in &set.rfcs {
            for (file, id) in rfc.retired() {
                cx.retired
                    .entry(id.value.as_str())
                    .or_insert((file, id.line));
            }
            for section in &rfc.sections {
                for block in &section.requirements {
                    if config.is_contract(rfc.number) {
                        let params = block.field("params").and_then(|f| f.value.as_array());
                        for item in params.into_iter().flatten() {
                            if let Some(name) = text(item, "name") {
                                cx.contract_params.insert(name);
                            }
                        }
                    }
                    let Some(field) = block.field("id") else {
                        continue;
                    };
                    let Some(id) = field.value.as_str() else {
                        continue;
                    };
                    let index = cx.requirements.len();
                    cx.requirements.push(Requirement {
                        id,
                        rfc: rfc.number,
                        file: section.file.as_str(),
                        line: field.line,
                        block,
                    });
                    cx.held.entry(id).or_insert(index);
                }
            }
        }
        cx
    }

    /// Adds the requirement's formulas and conditions to the set, and checks its fields.
    fn build(&mut self, r: Requirement<'a>) {
        let block = r.block;
        // A requirement at the permissive level, the last of two or more, doesn't add a formula
        // or a condition: its fields are still checked.
        let levels = &self.config.levels;
        let last = levels.last().filter(|_| levels.len() > 1);
        self.permissive = last.is_some_and(|last| block.text("level") == Some(last.as_str()));
        let compose = block.text("compose");
        let compose_line = line_of(block, "compose");
        let parts = strings(block.field("parts"));
        let parts_line = block
            .field("parts")
            .map_or(compose_line, |field| field.line);
        let conditions = strings(block.field("conditions"));

        // A requirement holds by itself unless it holds under conditions, a composition holds
        // it as a part, or it holds where its exception is false.
        if conditions.is_empty() && !self.parts.contains(r.id) && compose != Some("unless") {
            self.push(Formula::atom(r.id), r, r.line);
        }
        if !conditions.is_empty() {
            let line = line_of(block, "conditions");
            for &condition in &conditions {
                self.resolve(r, condition, "the condition", line, false);
                self.boundary(r, condition, "the condition", line);
                self.condition(condition, r, line);
            }
            let formula = all(atoms_of(&conditions)).implies(Formula::atom(r.id));
            self.push(formula, r, line);
        }

        match compose {
            Some(kind @ ("all_of" | "any_of" | "exactly_one")) => {
                if parts.is_empty() {
                    let message =
                        format!("`{kind}` has no part: `parts` lists the requirements it composes");
                    self.error(COMPOSITION, r, compose_line, message);
                } else {
                    for &part in &parts {
                        self.resolve(r, part, "the part", parts_line, false);
                        self.boundary(r, part, "the part", parts_line);
                    }
                    let body = match kind {
                        "all_of" => all(atoms_of(&parts)),
                        _ => any(atoms_of(&parts)),
                    };
                    #[cfg(any(feature = "batsat", feature = "varisat"))]
                    let iff = self.set.formulas.len();
                    self.push(Formula::atom(r.id).iff(body), r, compose_line);
                    if kind == "exactly_one" {
                        // The exclusion is one formula over every part, whose clauses grow
                        // linearly in their count, with no bound on it.
                        let exclusion = Formula::exactly_one(atoms_of(&parts));
                        self.push(Formula::atom(r.id).implies(exclusion), r, compose_line);
                        #[cfg(any(feature = "batsat", feature = "varisat"))]
                        if !self.permissive {
                            self.exclusions.insert(iff + 1, iff);
                        }
                    }
                }
            }
            Some("unless") => {
                if let [exception] = parts[..] {
                    self.resolve(r, exception, "the exception", parts_line, false);
                    self.boundary(r, exception, "the exception", parts_line);
                    self.condition(exception, r, parts_line);
                    let formula = Formula::atom(r.id).iff(Formula::atom(exception).not());
                    self.push(formula, r, compose_line);
                } else {
                    let count = parts.len();
                    let message = format!(
                        "`unless` holds one part, its exception, and `parts` lists {count}"
                    );
                    self.error(COMPOSITION, r, parts_line, message);
                }
            }
            None | Some("atomic") if !parts.is_empty() => {
                let message = "an `atomic` requirement has no parts: `compose` sets `all_of`, \
                               `any_of`, `exactly_one` or `unless` for them";
                self.error(COMPOSITION, r, parts_line, message.to_string());
            }
            _ => {}
        }

        self.relations(r);
        self.logic(r);
        self.params(r);
    }

    fn relations(&mut self, r: Requirement<'a>) {
        let Some(field) = r.block.field("relations") else {
            return;
        };
        let line = field.line;
        for item in field.value.as_array().into_iter().flatten() {
            let (Some(kind), Some(target)) = (text(item, "kind"), text(item, "target")) else {
                let message = "a relation holds `kind` and `target`, each a string";
                self.error(RELATION, r, line, message.to_string());
                continue;
            };
            if !RELATION_KINDS.contains(&kind) {
                let message = format!(
                    "`{kind}` isn't a relation kind: `depends_on`, `implies`, `refines`, \
                     `conflicts_with` or `supersedes`"
                );
                self.error(RELATION, r, line, message);
                continue;
            }
            let noun = "the relation's target";
            self.resolve(r, target, noun, line, kind == "supersedes");
            if kind == "supersedes" {
                continue;
            }
            self.boundary(r, target, noun, line);
            let (own, other) = (Formula::atom(r.id), Formula::atom(target));
            let formula = if kind == "conflicts_with" {
                Formula::And(vec![own, other]).not()
            } else {
                own.implies(other)
            };
            if !self.permissive {
                let origin = origin(r, line);
                let relation = Some(Relation {
                    kind: kind.to_owned(),
                    target: target.to_owned(),
                });
                self.set.formulas.push(Entry {
                    formula,
                    origin,
                    relation,
                });
            }
            if kind == "conflicts_with" {
                continue;
            }
            self.leads.entry(r.id).or_default().insert(target);
            if kind != "depends_on" {
                self.cycle.entry(r.id).or_default().insert(target);
            }
        }
    }

    fn logic(&mut self, r: Requirement<'a>) {
        let Some(field) = r.block.field("logic") else {
            return;
        };
        let line = field.line;
        for source in strings(Some(field)) {
            match parse(source) {
                Err(error) => {
                    let message = format!("`{source}` isn't a formula: {error}");
                    self.error(LOGIC, r, line, message);
                }
                Ok(formula) => {
                    let mut names = BTreeSet::new();
                    names_of(&formula, &mut names);
                    for name in &names {
                        self.resolve(r, name, "the formula's atom", line, false);
                        self.boundary(r, name, "the formula's atom", line);
                    }
                    self.joined(r, &names, line);
                    self.push(formula, r, line);
                }
            }
        }
    }

    /// Checks the requirement's parameters: their fields, their type, unit, value or source, and
    /// their bounds against the bounds the set states before them.
    fn params(&mut self, r: Requirement<'a>) {
        let Some(field) = r.block.field("params") else {
            return;
        };
        let line = field.line;
        for item in field.value.as_array().into_iter().flatten() {
            if let Some(message) = self.param(r, item, line) {
                self.error(PARAMETER, r, line, message);
            }
        }
    }

    /// Checks one parameter, and returns the first problem it finds.
    fn param(&mut self, r: Requirement<'a>, item: &'a Value, line: u32) -> Option<String> {
        let name = text(item, "name");
        let bound = text(item, "bound").filter(|bound| BOUNDS.contains(bound));
        // A parameter with a `source` doesn't state a bound: the bounds that other parameters of
        // the same name state hold on the value the source sets.
        let holds = match text(item, "source") {
            Some(source) => Some(Stated::Source(source)),
            None => bound.map(Stated::Bound),
        };
        let (Some(name), Some(holds)) = (name, holds) else {
            return Some(FIELDS_MESSAGE.to_string());
        };
        let Some(kind) = text(item, "type").filter(|kind| TYPES.contains(kind)) else {
            return Some(TYPE_MESSAGE.to_string());
        };
        match (unit_of(kind), text(item, "unit")) {
            (Some(expected), unit) if unit != Some(expected) => {
                return Some(format!("a `{kind}` parameter's `unit` is `{expected}`"));
            }
            (None, Some(_)) => {
                return Some(format!("a `{kind}` parameter doesn't hold a `unit`"));
            }
            _ => {}
        }
        let stated = self.kinds.get(name).copied();
        match stated {
            Some((first, file, at)) if first != kind => {
                return Some(format!(
                    "`{name}` is a `{kind}`, and a `{first}` at {file}:{at}"
                ));
            }
            Some(_) => {}
            None => {
                self.kinds.insert(name, (kind, r.file, line));
            }
        }
        let (amount, bound) = match (item.get("value"), holds) {
            (Some(_), Stated::Source(_)) => {
                return Some(format!(
                    "`{name}` holds a `value` and a `source`, and not both"
                ));
            }
            (None, Stated::Bound(_)) => {
                return Some(format!("`{name}` holds neither `value` nor `source`"));
            }
            (None, Stated::Source(_)) if item.get("bound").is_some() => {
                return Some(format!(
                    "`{name}` holds a `source`, so it doesn't hold a `bound`"
                ));
            }
            (None, Stated::Source(source)) => return self.source_problem(name, source),
            (Some(amount), Stated::Bound(bound)) => (amount, bound),
        };
        let Some(value) = number(amount) else {
            return Some(format!("`{name}`'s `value` is a number"));
        };
        if matches!(kind, "count" | "size") && !amount.is_integer() {
            return Some(format!("a `{kind}` parameter's `value` is a whole number"));
        }
        if kind == "fraction" && !(0.0..=1.0).contains(&value) {
            return Some(format!(
                "a `fraction`'s `value` is from 0 to 1, and {value} isn't"
            ));
        }
        let interval = self.bounds.entry(name).or_default();
        let found = problem(interval, name, bound, value);
        let file = r.file;
        tighten(interval, bound, Bound { value, file, line });
        found
    }

    /// The problem with a parameter's `source`, where it has one.
    fn source_problem(&self, name: &str, source: &str) -> Option<String> {
        match source {
            "deployment" => None,
            "contract" if self.contract_params.contains(name) => None,
            "contract" => Some(format!("no contract's RFC holds a parameter `{name}`")),
            _ => Some("a parameter's `source` is `deployment` or `contract`".to_string()),
        }
    }

    /// Whether `id` names a requirement of the set, adding a finding where it doesn't.
    fn resolve(&mut self, r: Requirement<'a>, id: &str, noun: &str, line: u32, retired: bool) {
        if self.held.contains_key(id) {
            return;
        }
        if let Some(&(file, at)) = self.retired.get(id) {
            if !retired {
                let message = format!("{noun} `{id}` is retired at {file}:{at}");
                self.error(RELATION_TARGET, r, line, message);
            }
            return;
        }
        let prefix = self.config.prefix.as_str();
        match parse_identifier(prefix, id) {
            None => {
                let message = format!("{noun} `{id}` isn't an identifier {prefix}-<rfc>-<n>");
                self.error(RELATION_TARGET, r, line, message);
            }
            Some((rfc, _)) if self.planned.contains(&rfc) => {
                let message = format!(
                    "{noun} `{id}` is in RFC {rfc}, which the index plans and no file holds yet"
                );
                self.warning(RELATION_UNRESOLVED, r, line, message);
            }
            Some((rfc, _)) => {
                let message = format!(
                    "no requirement holds {noun} `{id}`, and the index doesn't plan RFC {rfc}"
                );
                self.error(RELATION_TARGET, r, line, message);
            }
        }
    }

    /// Adds a finding where `id` is a requirement of another system than the requirement's own.
    fn boundary(&mut self, r: Requirement<'a>, id: &str, noun: &str, line: u32) {
        let Some(own) = self.system_of(r.rfc) else {
            return;
        };
        let Some(other) = self.rfc_of(id).and_then(|number| self.system_of(number)) else {
            return;
        };
        if own != other {
            let message = format!(
                "{noun} `{id}` is a requirement of system `{other}`, and this one is of system \
                 `{own}`: two systems meet only through the requirements of a contract RFC"
            );
            self.error(SYSTEM_BOUNDARY, r, line, message);
        }
    }

    /// Adds a finding where a formula that a contract RFC, or an RFC of no system, holds joins
    /// the requirements of two systems or more. A formula of a system's own RFC is checked atom
    /// by atom, by [`Self::boundary`].
    fn joined(&mut self, r: Requirement<'a>, names: &BTreeSet<String>, line: u32) {
        if self.system_of(r.rfc).is_some() {
            return;
        }
        let systems: BTreeSet<&str> = names
            .iter()
            .filter_map(|name| self.rfc_of(name))
            .filter_map(|number| self.system_of(number))
            .collect();
        if systems.len() > 1 {
            let list: Vec<String> = systems.iter().map(|system| format!("`{system}`")).collect();
            let message = format!(
                "the formula joins requirements of systems {}: two systems meet only through \
                 the requirements of a contract RFC",
                list.join(", ")
            );
            self.error(SYSTEM_BOUNDARY, r, line, message);
        }
    }

    /// The system an RFC is of, where it isn't a contract RFC.
    fn system_of(&self, number: u32) -> Option<&'a str> {
        let config = self.config;
        if config.is_contract(number) {
            return None;
        }
        let system = config
            .systems
            .iter()
            .find(|system| system.rfcs.contains(number));
        system.map(|system| system.name.as_str())
    }

    /// The RFC of an identifier: the RFC that holds it, or else the one its form names.
    fn rfc_of(&self, id: &str) -> Option<u32> {
        if let Some(&index) = self.held.get(id) {
            return Some(self.requirements[index].rfc);
        }
        parse_identifier(&self.config.prefix, id).map(|(rfc, _)| rfc)
    }

    /// Adds to the formula set each atom of its formulas and its conditions, with the RFC, the
    /// section file, the level and the polarity of the requirement that holds it.
    fn atoms(&mut self) {
        let mut names = BTreeSet::new();
        for entry in &self.set.formulas {
            names_of(&entry.formula, &mut names);
        }
        for condition in &self.set.conditions {
            names.insert(condition.atom.clone());
        }
        for id in names {
            let index = self.held.get(id.as_str()).copied();
            let held = index.map(|index| self.requirements[index]);
            let text = |key: &str| held.and_then(|r| r.block.text(key)).map(str::to_owned);
            let atom = Atom {
                rfc: self.rfc_of(&id),
                section: held.map(|r| r.file.to_owned()),
                level: text("level"),
                polarity: text("polarity"),
                id,
            };
            self.set.atoms.push(atom);
        }
    }

    /// Adds a finding for each cycle of `implies` and `refines` relations.
    fn cycles(&mut self) {
        let edges = std::mem::take(&mut self.cycle);
        for component in components(&edges) {
            let first = component[0];
            let cyclic = component.len() > 1
                || edges
                    .get(first)
                    .is_some_and(|targets| targets.contains(first));
            let Some(&index) = self.held.get(first) else {
                continue;
            };
            if !cyclic {
                continue;
            }
            let r = self.requirements[index];
            let members: Vec<String> = component.iter().map(|id| format!("`{id}`")).collect();
            let members = members.join(", ");
            let message =
                format!("`implies` and `refines` relations form a cycle through {members}");
            self.error(RELATION_CYCLE, r, line_of(r.block, "relations"), message);
        }
    }

    /// Adds a finding for each requirement required at the first level whose relations lead to
    /// a requirement forbidden at it. The walk starts from each forbidden requirement and goes
    /// back along the relations, so the check reads the relations once for each requirement
    /// forbidden at the first level, and not once for each one required at it.
    fn polarity(&mut self) {
        let config = self.config;
        let Some(top) = config.levels.first() else {
            return;
        };
        let top = top.as_str();
        let at = |block: &Block, polarity: &str| {
            block.text("level") == Some(top) && block.text("polarity") == Some(polarity)
        };
        let mut reverse: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (&from, targets) in &self.leads {
            for &to in targets {
                reverse.entry(to).or_default().insert(from);
            }
        }
        let mut found = Vec::new();
        for (index, forbidden) in self.requirements.iter().enumerate() {
            if self.held.get(forbidden.id) != Some(&index) || !at(forbidden.block, "forbidden") {
                continue;
            }
            let id = forbidden.id;
            for node in leading_to(&reverse, id) {
                let Some(&other) = self.held.get(node) else {
                    continue;
                };
                let r = self.requirements[other];
                if at(r.block, "required") {
                    let message = format!(
                        "the requirement is required at {top}, and its relations lead to `{id}`, \
                         which is forbidden at {top}"
                    );
                    found.push((r, message));
                }
            }
        }
        for (r, message) in found {
            self.error(POLARITY_CONFLICT, r, r.line, message);
        }
    }

    /// Runs checks 1 and 2 over the formula set, or reads their result from `cache`.
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    fn solve<B: Backend + Default, C: Cache>(&mut self, cache: &C) {
        let found = cached_consistency::<B, _>(&self.set, cache);
        let conflict = found.conflict.unwrap_or_default();
        let shown: Vec<String> = conflict
            .iter()
            .map(|&index| self.shown(index, &conflict))
            .collect();
        let formulas = &self.set.formulas;
        for (at, &index) in conflict.iter().enumerate() {
            let entry = &formulas[index];
            let others: Vec<String> = conflict
                .iter()
                .enumerate()
                .filter(|&(other, _)| other != at)
                .map(|(other, &place)| {
                    let origin = &formulas[place].origin;
                    format!("{} at {}:{}", shown[other], origin.file, origin.line)
                })
                .collect();
            let message = if others.is_empty() {
                format!("{} can't hold by itself", shown[at])
            } else {
                let others = others.join(", ");
                format!("{} can't hold together with {others}", shown[at])
            };
            self.found
                .push(at_origin(UNSATISFIABLE, &entry.origin, message));
        }
        for &index in &found.vacuous {
            let condition = &self.set.conditions[index];
            let atom = &condition.atom;
            let message = format!(
                "`{atom}` can't be true while the rest of the set holds, so this requirement \
                 holds only vacuously"
            );
            self.found
                .push(at_origin(CONDITION_VACUOUS, &condition.origin, message));
        }
    }

    /// The text that a finding of check 1 shows for the formula at `index`, between backticks.
    /// A composed `exactly_one`'s `R <-> (P1 | ... | Pn)` and its exclusion each show, among
    /// their parts, each part that a formula of `conflict` other than the composition's own two
    /// formulas names, and `...` in place of the others: a part that none of them names can be
    /// false without making the conflict's formulas hold together, so it isn't part of the
    /// conflict.
    #[cfg(any(feature = "batsat", feature = "varisat"))]
    fn shown(&self, index: usize, conflict: &[usize]) -> String {
        let formula = &self.set.formulas[index].formula;
        let whole = || format!("`{formula}`");
        // The composition's own two formulas: `exclusions` holds, at the index of its exclusion,
        // the index of its `<->`, which comes just before the exclusion.
        let (iff, exclusion) = match self.exclusions.get(&index) {
            Some(&iff) => (iff, index),
            None if self.exclusions.get(&(index + 1)) == Some(&index) => (index, index + 1),
            None => return whole(),
        };
        let (own, parts, op, open, between) = match formula {
            Formula::Implies(own, body) => match &**body {
                Formula::ExactlyOne(parts) => (own, parts, "->", "exactly_one(", ", "),
                _ => return whole(),
            },
            Formula::Iff(own, body) => match &**body {
                Formula::Or(parts) => (own, parts, "<->", "(", " | "),
                _ => return whole(),
            },
            _ => return whole(),
        };
        let mut named = BTreeSet::new();
        for &other in conflict {
            if other != iff && other != exclusion {
                names_of(&self.set.formulas[other].formula, &mut named);
            }
        }
        let mut listed: Vec<String> = parts
            .iter()
            .filter(|part| matches!(part, Formula::Atom(name) if named.contains(name)))
            .map(ToString::to_string)
            .collect();
        if listed.len() < parts.len() {
            listed.push("...".to_owned());
        }
        format!("`({own} {op} {open}{}))`", listed.join(between))
    }

    /// Finds each held requirement that a held requirement's `supersedes` relation retires,
    /// before any requirement is built, so the checks read only the requirements that still apply.
    /// Each requirement of a cycle of `supersedes` relations, a requirement that supersedes
    /// itself among them, gets a finding, since the cycle retires each of them and nothing
    /// replaces them.
    fn supersede(&mut self) {
        let mut edges: BTreeMap<&'a str, BTreeSet<&'a str>> = BTreeMap::new();
        for (index, &r) in self.requirements.iter().enumerate() {
            if self.held.get(r.id) != Some(&index) {
                continue;
            }
            let Some(field) = r.block.field("relations") else {
                continue;
            };
            for item in field.value.as_array().into_iter().flatten() {
                let kind = text(item, "kind");
                let (Some("supersedes"), Some(target)) = (kind, text(item, "target")) else {
                    continue;
                };
                if self.held.contains_key(target) {
                    self.superseded.insert(target);
                    edges.entry(r.id).or_default().insert(target);
                }
            }
        }
        for component in components(&edges) {
            let first = component[0];
            let itself = edges
                .get(first)
                .is_some_and(|targets| targets.contains(first));
            let message = if component.len() > 1 {
                let members: Vec<String> = component.iter().map(|id| format!("`{id}`")).collect();
                let members = members.join(", ");
                format!(
                    "`supersedes` relations form a cycle through {members}, so each of them is \
                     retired and nothing replaces them"
                )
            } else if itself {
                format!("`{first}` supersedes itself, so it is retired and nothing replaces it")
            } else {
                continue;
            };
            for id in component {
                let Some(&index) = self.held.get(id) else {
                    continue;
                };
                let r = self.requirements[index];
                self.error(RELATION, r, line_of(r.block, "relations"), message.clone());
            }
        }
    }

    /// Finds the requirements that a composition holds as its parts, or as its exception,
    /// after `supersede`, so a part of a retired composition holds by itself.
    fn compositions(&mut self) {
        for &r in &self.requirements {
            if self.superseded.contains(r.id) {
                continue;
            }
            let parts = strings(r.block.field("parts"));
            match r.block.text("compose") {
                Some("all_of" | "any_of" | "exactly_one") => self.parts.extend(parts),
                Some("unless") => {
                    if let [exception] = parts[..] {
                        self.parts.insert(exception);
                    }
                }
                _ => {}
            }
        }
    }

    fn push(&mut self, formula: Formula, r: Requirement<'a>, line: u32) {
        if self.permissive {
            return;
        }
        let origin = origin(r, line);
        let relation = None;
        self.set.formulas.push(Entry {
            formula,
            origin,
            relation,
        });
    }

    /// Adds a condition of the requirement, unless the requirement is at the permissive level.
    fn condition(&mut self, atom: &str, r: Requirement<'a>, line: u32) {
        if self.permissive {
            return;
        }
        let origin = origin(r, line);
        let atom = atom.to_owned();
        self.set.conditions.push(Condition { atom, origin });
    }

    fn error(&mut self, rule: &str, r: Requirement<'a>, line: u32, message: String) {
        let finding = Finding::error(rule, r.file, line, Some(r.id), message);
        self.found.push(finding);
    }

    fn warning(&mut self, rule: &str, r: Requirement<'a>, line: u32, message: String) {
        let finding = Finding::warning(rule, r.file, line, Some(r.id), message);
        self.found.push(finding);
    }
}

/// A finding that fails the check, at the place a formula or a condition comes from.
#[cfg(any(feature = "batsat", feature = "varisat"))]
fn at_origin(rule: &str, origin: &Origin, message: String) -> Finding {
    let requirement = Some(origin.requirement.as_str());
    Finding::error(rule, &origin.file, origin.line, requirement, message)
}

/// What is wrong with a parameter's bound against the bounds the set states before it.
fn problem(interval: &Interval<'_>, name: &str, bound: &str, value: f64) -> Option<String> {
    let at = |b: Bound<'_>| format!("{} at {}:{}", b.value, b.file, b.line);
    let below = |b: Option<Bound<'_>>| b.filter(|b| value < b.value).map(at);
    let above = |b: Option<Bound<'_>>| b.filter(|b| value > b.value).map(at);
    match bound {
        "exact" => {
            if let Some(exact) = interval.exact {
                let exact = at(exact);
                Some(format!(
                    "`{name}` has a second exact value, {value}, beside {exact}"
                ))
            } else if let Some(min) = below(interval.min) {
                Some(format!(
                    "`{name}`'s exact value {value} is below its minimum {min}"
                ))
            } else {
                let max = above(interval.max)?;
                Some(format!(
                    "`{name}`'s exact value {value} is above its maximum {max}"
                ))
            }
        }
        "min" => {
            if let Some(max) = above(interval.max) {
                Some(format!(
                    "`{name}`'s minimum {value} is above its maximum {max}"
                ))
            } else {
                let exact = above(interval.exact)?;
                Some(format!(
                    "`{name}`'s minimum {value} is above its exact value {exact}"
                ))
            }
        }
        _ => {
            if let Some(min) = below(interval.min) {
                Some(format!(
                    "`{name}`'s maximum {value} is below its minimum {min}"
                ))
            } else {
                let exact = below(interval.exact)?;
                Some(format!(
                    "`{name}`'s maximum {value} is below its exact value {exact}"
                ))
            }
        }
    }
}

/// Keeps the tightest minimum and maximum, and the first exact value.
fn tighten<'a>(interval: &mut Interval<'a>, bound: &str, b: Bound<'a>) {
    match bound {
        "exact" => {
            if interval.exact.is_none() {
                interval.exact = Some(b);
            }
        }
        "min" => {
            if interval.min.is_none_or(|min| b.value > min.value) {
                interval.min = Some(b);
            }
        }
        _ => {
            if interval.max.is_none_or(|max| b.value < max.value) {
                interval.max = Some(b);
            }
        }
    }
}

/// The strongly connected components of the graph, each sorted, by Kosaraju's two passes.
fn components<'a>(edges: &BTreeMap<&'a str, BTreeSet<&'a str>>) -> Vec<Vec<&'a str>> {
    let empty = BTreeSet::new();
    let mut nodes: BTreeSet<&'a str> = edges.keys().copied().collect();
    let mut reverse: BTreeMap<&'a str, BTreeSet<&'a str>> = BTreeMap::new();
    for (&from, targets) in edges {
        for &to in targets {
            nodes.insert(to);
            reverse.entry(to).or_default().insert(from);
        }
    }
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    for &start in &nodes {
        if !seen.insert(start) {
            continue;
        }
        let mut stack = vec![(start, edges.get(start).unwrap_or(&empty).iter())];
        while let Some((node, targets)) = stack.last_mut() {
            match targets.next() {
                Some(&next) => {
                    if seen.insert(next) {
                        let targets = edges.get(next).unwrap_or(&empty).iter();
                        stack.push((next, targets));
                    }
                }
                None => {
                    let node = *node;
                    order.push(node);
                    stack.pop();
                }
            }
        }
    }
    let mut assigned = BTreeSet::new();
    let mut found = Vec::new();
    for &start in order.iter().rev() {
        if !assigned.insert(start) {
            continue;
        }
        let mut component = vec![start];
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            for &previous in reverse.get(node).unwrap_or(&empty) {
                if assigned.insert(previous) {
                    component.push(previous);
                    stack.push(previous);
                }
            }
        }
        component.sort_unstable();
        found.push(component);
    }
    found
}

/// The nodes whose edges lead to `start`, through one edge or more, read from the graph's edges
/// reversed: `reverse` holds each target with the nodes whose edges lead to it.
fn leading_to<'a>(
    reverse: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    start: &'a str,
) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::new();
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        for &previous in reverse.get(node).into_iter().flatten() {
            if reached.insert(previous) {
                stack.push(previous);
            }
        }
    }
    reached
}

fn origin(r: Requirement<'_>, line: u32) -> Origin {
    Origin {
        requirement: r.id.to_owned(),
        file: r.file.to_owned(),
        line,
    }
}

/// The line of the block's field of that key, or of the block where it doesn't hold one.
fn line_of(block: &Block, key: &str) -> u32 {
    block.field(key).map_or(block.line, |field| field.line)
}

/// The strings of an array field.
fn strings(field: Option<&Field>) -> Vec<&str> {
    let items = field.and_then(|field| field.value.as_array());
    items
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The string of a table's key.
/// The unit a parameter of the type states, where one does.
fn unit_of(kind: &str) -> Option<&'static str> {
    match kind {
        "duration" => Some("s"),
        "size" => Some("B"),
        "rate" => Some("per_s"),
        _ => None,
    }
}

fn text<'v>(item: &'v Value, key: &str) -> Option<&'v str> {
    item.get(key)?.as_str()
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(integer) => Some(*integer as f64),
        Value::Float(float) => Some(*float),
        _ => None,
    }
}

fn atoms_of(ids: &[&str]) -> Vec<Formula> {
    ids.iter().map(|&id| Formula::atom(id)).collect()
}

/// Each atom is true; one atom is itself.
fn all(mut atoms: Vec<Formula>) -> Formula {
    if atoms.len() == 1 {
        return atoms.remove(0);
    }
    Formula::And(atoms)
}

/// One atom is true; one atom is itself.
fn any(mut atoms: Vec<Formula>) -> Formula {
    if atoms.len() == 1 {
        return atoms.remove(0);
    }
    Formula::at_least_one(atoms)
}

/// The names of the formula's atoms. It keeps the parts still to read on a stack on the heap, so
/// a formula may nest as deep as memory allows.
fn names_of(formula: &Formula, names: &mut BTreeSet<String>) {
    let mut pending = vec![formula];
    while let Some(formula) = pending.pop() {
        match formula {
            Formula::Atom(name) => {
                names.insert(name.clone());
            }
            Formula::Not(inner) => pending.push(inner),
            Formula::And(parts) | Formula::Or(parts) => pending.extend(parts),
            Formula::ExactlyOne(parts) => pending.extend(parts),
            Formula::Implies(a, b) | Formula::Iff(a, b) => {
                pending.push(a);
                pending.push(b);
            }
        }
    }
}

/// What checks 1 and 2 found in a formula set.
#[cfg(any(feature = "batsat", feature = "varisat"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Consistency {
    /// Check 1: where the formulas contradict each other, the indexes of a minimal subset of
    /// them that does, in the order of the set's formulas: leaving out any one of them leaves
    /// the rest satisfiable. `None` where every formula holds together.
    pub conflict: Option<Vec<usize>>,
    /// Check 2: the indexes of the conditions that can't hold while every formula does, in the
    /// order of the set's conditions. Empty where check 1 found a conflict, since then no
    /// condition can hold.
    pub vacuous: Vec<usize>,
}

/// Runs checks 1 and 2 over `set` in a new backend of type `B`.
#[cfg(any(feature = "batsat", feature = "varisat"))]
#[deprecated(note = "use solver-free checks and verify requirements in external proofs")]
pub fn consistency<B: Backend + Default>(set: &FormulaSet) -> Consistency {
    solve::<B>(set)
}

#[cfg(any(feature = "batsat", feature = "varisat"))]
fn solve<B: Backend + Default>(set: &FormulaSet) -> Consistency {
    let mut encoding = Encoding::new(B::default(), set);
    let selectors = encoding.selectors().to_vec();
    let conflict = match encoding.solve(&selectors) {
        Answer::Sat => None,
        Answer::Unsat { core } => Some(minimal_conflict(&mut encoding, &selectors, &core)),
    };
    let mut vacuous = Vec::new();
    if conflict.is_none() {
        let mut assumptions = selectors;
        // One solve for each distinct atom: the conditions that share an atom share its answer.
        let mut holds: BTreeMap<Lit, bool> = BTreeMap::new();
        for (index, condition) in set.conditions.iter().enumerate() {
            let atom = encoding
                .atom_lit(&condition.atom)
                .expect("the encoding holds each condition's atom");
            let can_hold = *holds.entry(atom).or_insert_with(|| {
                assumptions.push(atom);
                let answer = encoding.solve(&assumptions);
                assumptions.pop();
                answer == Answer::Sat
            });
            if !can_hold {
                vacuous.push(index);
            }
        }
    }
    Consistency { conflict, vacuous }
}

/// The result of checks 1 and 2 over `set`, as [`solve`] returns it under the backend `B`,
/// read from `cache` where it keeps one for `B`'s type name and the set's formulas and conditions.
/// Every result is kept, a conflict too: its key holds `B`'s type name, since a conflict's minimal
/// subset starts from the backend's core, so a check with a cache returns what a check with
/// [`NoCache`] returns under the same backend.
#[cfg(any(feature = "batsat", feature = "varisat"))]
pub(crate) fn cached_consistency<B: Backend + Default, C: Cache>(
    set: &FormulaSet,
    cache: &C,
) -> Consistency {
    if !cache.keeps() {
        return solve::<B>(set);
    }
    let key = artifact::consistency_key(std::any::type_name::<B>(), set);
    let kept = cache.get(&key);
    let read = kept.and_then(|bytes| artifact::decode_consistency(&bytes, set));
    if let Some(read) = read {
        return read;
    }
    let found = solve::<B>(set);
    cache.put(key, artifact::encode_consistency(&found));
    found
}

/// A minimal subset of the formulas that contradict each other, by their indexes. It starts
/// from the formulas of the backend's core, and leaves out one formula at a time, keeping each
/// removal that leaves the rest contradictory. Each later core narrows the candidates again.
#[cfg(any(feature = "batsat", feature = "varisat"))]
fn minimal_conflict<B: Backend>(
    encoding: &mut Encoding<B>,
    selectors: &[Lit],
    core: &[Lit],
) -> Vec<usize> {
    let mut kept = narrow(selectors, 0..selectors.len(), core);
    let mut next = 0;
    while next < kept.len() {
        let mut trial = kept.clone();
        trial.remove(next);
        let assumptions: Vec<Lit> = trial.iter().map(|&index| selectors[index]).collect();
        match encoding.solve(&assumptions) {
            Answer::Sat => next += 1,
            Answer::Unsat { core } => kept = narrow(selectors, trial, &core),
        }
    }
    kept
}

/// The indexes of `candidates` whose selector `core` holds, in their order.
#[cfg(any(feature = "batsat", feature = "varisat"))]
fn narrow(
    selectors: &[Lit],
    candidates: impl IntoIterator<Item = usize>,
    core: &[Lit],
) -> Vec<usize> {
    let core: BTreeSet<Lit> = core.iter().copied().collect();
    candidates
        .into_iter()
        .filter(|&index| core.contains(&selectors[index]))
        .collect()
}

#[cfg(all(test, any(feature = "batsat", feature = "varisat")))]
mod tests {
    #![allow(deprecated)]
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use toml::Value;

    use super::{cached_consistency, check, consistency, names_of, Consistency, UNSATISFIABLE};
    use crate::config::Config;
    use crate::logic::{parse, Condition, Encoding, Entry, Formula, FormulaSet, Origin};
    use crate::model::{Block, Field, Rfc, Section, Set};
    use crate::solver::{Answer, Backend, Lit};
    use crate::{ByteVec, Cache, Finding, Key, Tree};

    fn origin(requirement: &str) -> Origin {
        Origin {
            requirement: requirement.to_owned(),
            file: "rfcs/EX-1.md".to_owned(),
            line: 1,
        }
    }

    fn set(formulas: &[&str], conditions: &[&str]) -> FormulaSet {
        let formulas = formulas
            .iter()
            .enumerate()
            .map(|(index, text)| Entry {
                formula: parse(text).unwrap(),
                origin: origin(&format!("EX-{}", index + 1)),
                relation: None,
            })
            .collect();
        let conditions = conditions
            .iter()
            .map(|atom| Condition {
                atom: (*atom).to_owned(),
                origin: origin("EX-0"),
            })
            .collect();
        FormulaSet {
            atoms: Vec::new(),
            formulas,
            conditions,
        }
    }

    /// A backend whose every core is the whole of its assumptions, which no minimal subset is.
    #[derive(Default)]
    struct Wide<B>(B);

    impl<B: Backend> Backend for Wide<B> {
        fn new_var(&mut self) -> Lit {
            self.0.new_var()
        }

        fn add_clause(&mut self, clause: &[Lit]) {
            self.0.add_clause(clause);
        }

        fn solve(&mut self, assumptions: &[Lit]) -> Answer {
            match self.0.solve(assumptions) {
                Answer::Sat => Answer::Sat,
                Answer::Unsat { .. } => Answer::Unsat {
                    core: assumptions.to_vec(),
                },
            }
        }
    }

    thread_local! {
        static SOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A backend that counts its solves on the thread that runs it.
    #[derive(Default)]
    struct Counted<B>(B);

    impl<B: Backend> Backend for Counted<B> {
        fn new_var(&mut self) -> Lit {
            self.0.new_var()
        }

        fn add_clause(&mut self, clause: &[Lit]) {
            self.0.add_clause(clause);
        }

        fn solve(&mut self, assumptions: &[Lit]) -> Answer {
            SOLVES.with(|count| count.set(count.get() + 1));
            self.0.solve(assumptions)
        }
    }

    fn empty_set<B: Backend + Default>() {
        assert_eq!(
            consistency::<B>(&FormulaSet::default()),
            Consistency::default()
        );
    }

    /// The atoms of a formula of 100,000 nested `!`, and of one of 100,000 nested parentheses,
    /// found without overflowing the stack, and the atoms of each part of an `exactly_one(...)`
    /// call, a negated part among them.
    #[test]
    fn names_of_a_deep_formula() {
        const DEPTH: usize = 100_000;
        let negation = format!("{}a", "!".repeat(DEPTH));
        let parentheses = format!("{}a{}", "(b & ".repeat(DEPTH), ")".repeat(DEPTH));
        let call = "exactly_one(a, b, !c)".to_owned();
        for (text, atoms) in [
            (negation, vec!["a"]),
            (parentheses, vec!["a", "b"]),
            (call, vec!["a", "b", "c"]),
        ] {
            let mut names = BTreeSet::new();
            names_of(&parse(&text).unwrap(), &mut names);
            assert_eq!(names.iter().map(String::as_str).collect::<Vec<_>>(), atoms);
        }
    }

    fn consistent_set<B: Backend + Default>() {
        let found = consistency::<B>(&set(&["a -> b", "b -> c", "!d"], &["a", "c"]));
        assert_eq!(found, Consistency::default());
    }

    fn conflict_is_minimal<B: Backend + Default>() {
        let formulas = ["a", "b", "a -> c", "c -> !a", "d | b"];
        let found = consistency::<B>(&set(&formulas, &["b"]));
        assert_eq!(found.conflict, Some(vec![0, 2, 3]));
        assert!(found.vacuous.is_empty());
    }

    fn conflict_is_one_of_two<B: Backend + Default>() {
        let found = consistency::<B>(&set(&["a", "!a", "b", "!b"], &[]));
        let conflict = found.conflict.unwrap();
        assert!(conflict == [0, 1] || conflict == [2, 3], "{conflict:?}");
    }

    fn minimal_from_a_wide_core<B: Backend + Default>() {
        let formulas = ["a", "b", "c <-> b", "!a", "d", "e -> a"];
        let found = consistency::<Wide<B>>(&set(&formulas, &[]));
        assert_eq!(found.conflict, Some(vec![0, 3]));
    }

    fn minimal_from_a_wide_core_of_three<B: Backend + Default>() {
        let formulas = ["x", "y", "x -> p", "y -> q", "!(p & q)", "z"];
        let found = consistency::<Wide<B>>(&set(&formulas, &[]));
        assert_eq!(found.conflict, Some(vec![0, 1, 2, 3, 4]));
    }

    fn vacuous_condition<B: Backend + Default>() {
        let formulas = ["e -> f", "e -> !f", "g -> f"];
        let found = consistency::<B>(&set(&formulas, &["e", "g", "h"]));
        assert_eq!(found.conflict, None);
        assert_eq!(found.vacuous, vec![0]);
    }

    fn condition_vacuous_through_exactly_one<B: Backend + Default>() {
        let formulas = ["r <-> (p | q)", "r -> exactly_one(p, q)", "!p", "!q"];
        let found = consistency::<B>(&set(&formulas, &["r", "p"]));
        assert_eq!(found.conflict, None);
        assert_eq!(found.vacuous, vec![0, 1]);
    }

    fn one_solve_per_distinct_atom<B: Backend + Default>() {
        SOLVES.with(|count| count.set(0));
        let formulas = ["e -> f", "e -> !f"];
        let found = consistency::<Counted<B>>(&set(&formulas, &["e", "g", "e", "g"]));
        assert_eq!(found.conflict, None);
        assert_eq!(found.vacuous, vec![0, 2]);
        // One solve for check 1, and one for each of the two distinct atoms.
        assert_eq!(SOLVES.with(std::cell::Cell::get), 3);
    }

    /// A cache that keeps each artifact in memory.
    #[derive(Default)]
    struct Memory(RefCell<BTreeMap<Key, ByteVec>>);

    impl Cache for Memory {
        fn get(&self, key: &Key) -> Option<ByteVec> {
            self.0.borrow().get(key).cloned()
        }

        fn put(&self, key: Key, artifact: ByteVec) {
            self.0.borrow_mut().insert(key, artifact);
        }
    }

    fn a_consistent_result_is_read_from_the_cache<B: Backend + Default>() {
        let cache = Memory::default();
        let consistent = set(&["e -> f", "e -> !f"], &["e", "f"]);
        let found = cached_consistency::<Counted<B>, _>(&consistent, &cache);
        assert_eq!(found, consistency::<B>(&consistent));
        assert_eq!(found.vacuous, vec![0]);
        assert_eq!(cache.0.borrow().len(), 1);
        SOLVES.with(|count| count.set(0));
        let read = cached_consistency::<Counted<B>, _>(&consistent, &cache);
        assert_eq!(read, found);
        assert_eq!(SOLVES.with(std::cell::Cell::get), 0);
    }

    fn a_conflict_is_read_from_the_cache<B: Backend + Default>() {
        let cache = Memory::default();
        let conflicting = set(&["a", "b", "!a"], &["a"]);
        let found = cached_consistency::<Counted<B>, _>(&conflicting, &cache);
        assert_eq!(found, consistency::<B>(&conflicting));
        assert_eq!(found.conflict, Some(vec![0, 2]));
        assert_eq!(cache.0.borrow().len(), 1);
        SOLVES.with(|count| count.set(0));
        let read = cached_consistency::<Counted<B>, _>(&conflicting, &cache);
        assert_eq!(read, found);
        assert_eq!(SOLVES.with(std::cell::Cell::get), 0);
    }

    fn each_backend_keeps_its_own_result<B: Backend + Default>() {
        let cache = Memory::default();
        let conflicting = set(&["a", "!a", "b", "!b"], &["a"]);
        let found = cached_consistency::<B, _>(&conflicting, &cache);
        assert_eq!(found, consistency::<B>(&conflicting));
        let wide = cached_consistency::<Wide<B>, _>(&conflicting, &cache);
        assert_eq!(wide, consistency::<Wide<B>>(&conflicting));
        assert_eq!(cache.0.borrow().len(), 2);
    }

    /// The path of the section file of the sets the tests below build.
    const GREETING: &str = "rfcs/0001-greetings/01-greeting.toml";

    /// A configuration of the prefix `EX`, three levels, and one system of RFCs 1 to 99.
    const SPEC: &str = r#"prefix = "EX"
levels = ["MUST", "SHOULD", "MAY"]

[paths]
rfcs = "rfcs"
rendered = "rendered"
requirements = "requirements"

[[system]]
name = "core"
first = 1
last = 99
"#;

    fn config() -> Config {
        let mut tree = Tree::default();
        let bytes = ByteVec::from(SPEC.to_owned());
        tree.files.insert(crate::config::FILE.to_owned(), bytes);
        let mut findings = Vec::new();
        let config = crate::config::load(&tree, &mut findings);
        assert_eq!(findings, []);
        config.expect("the configuration loads")
    }

    fn field(key: &str, line: u32, value: Value) -> Field {
        Field::new(key.to_owned(), line, value)
    }

    /// The identifier of RFC 0001's requirement `n`.
    fn id(n: usize) -> String {
        format!("EX-0001-{n:03}")
    }

    /// A set whose section file at [`GREETING`] holds EX-0001-001, which composes `parts`
    /// requirements under `exactly_one`, with its `id` at line 10 and its `compose` at line 14,
    /// and the parts, EX-0001-002 on, each a requirement that holds only its `id`, one every 10
    /// lines from line 20. With `logic`, a last requirement after the parts holds that formula as
    /// its `logic`, 4 lines below its `id`.
    fn composed(parts: usize, logic: Option<&str>) -> Set {
        let names: Vec<Value> = (2..parts + 2).map(|n| Value::String(id(n))).collect();
        let mut requirements = vec![Block {
            line: 10,
            fields: vec![
                field("id", 10, Value::String(id(1))),
                field("compose", 14, Value::String("exactly_one".to_owned())),
                field("parts", 15, Value::Array(names)),
            ],
        }];
        let at = |n: usize| u32::try_from(20 + 10 * n).expect("a line of the file");
        for n in 0..parts {
            let fields = vec![field("id", at(n), Value::String(id(n + 2)))];
            requirements.push(Block {
                line: at(n),
                fields,
            });
        }
        if let Some(logic) = logic {
            let line = at(parts);
            let formulas = Value::Array(vec![Value::String(logic.to_owned())]);
            let fields = vec![
                field("id", line, Value::String(id(parts + 2))),
                field("logic", line + 4, formulas),
            ];
            requirements.push(Block { line, fields });
        }
        set_of(requirements)
    }

    /// A set whose section file at [`GREETING`] holds `requirements`.
    fn set_of(requirements: Vec<Block>) -> Set {
        let mut section = Section::new(GREETING.to_owned(), 1);
        section.requirements = requirements;
        let mut rfc = Rfc::new("rfcs/0001-greetings".to_owned(), 1);
        rfc.sections.push(section);
        Set {
            index: None,
            rfcs: vec![rfc],
        }
    }

    thread_local! {
        static CLAUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A backend that counts the clauses it is given on the thread that runs it.
    struct Clauses<B>(B);

    impl<B: Backend> Backend for Clauses<B> {
        fn new_var(&mut self) -> Lit {
            self.0.new_var()
        }

        fn add_clause(&mut self, clause: &[Lit]) {
            CLAUSES.with(|count| count.set(count.get() + 1));
            self.0.add_clause(clause);
        }

        fn solve(&mut self, assumptions: &[Lit]) -> Answer {
            self.0.solve(assumptions)
        }
    }

    /// Whether the formulas of `selectors` hold together with each atom of `atoms` at its value.
    fn holds<B: Backend>(
        encoding: &mut Encoding<B>,
        selectors: &[Lit],
        atoms: &[(&str, bool)],
    ) -> bool {
        let mut assumptions = selectors.to_vec();
        for &(name, value) in atoms {
            let lit = encoding.atom_lit(name).expect("an atom of the set");
            assumptions.push(if value { lit } else { !lit });
        }
        matches!(encoding.solve(&assumptions), Answer::Sat)
    }

    /// Each atom of `names`, true where its index is in `true_at` and false elsewhere.
    fn assume<'a>(names: &'a [String], true_at: &[usize]) -> Vec<(&'a str, bool)> {
        names
            .iter()
            .enumerate()
            .map(|(at, name)| (name.as_str(), true_at.contains(&at)))
            .collect()
    }

    /// The number of parts of the wide composition.
    const PARTS: usize = 100_000;

    /// A composition of 100,000 parts under `exactly_one` adds three formulas, each of
    /// EX-0001-001: the requirement at its `id` line, and at its `compose` line its `<->` over
    /// the parts and its exclusion, in clauses linear in the parts. They hold where exactly one
    /// part is true, and don't where two parts or none are. Without the requirement's own
    /// formula, they hold where it and every part are false, and don't where it is false and a
    /// part is true.
    fn wide_composition<B: Backend + Default>() {
        let mut findings = Vec::new();
        let formula_set = check::<B>(&config(), &composed(PARTS, None), &mut findings);
        assert_eq!(findings, []);
        let own = id(1);
        let parts: Vec<String> = (2..PARTS + 2).map(id).collect();
        let atoms = || parts.iter().map(Formula::atom).collect::<Vec<_>>();
        let expected = [
            (Formula::atom(&own), 10),
            (Formula::atom(&own).iff(Formula::at_least_one(atoms())), 14),
            (
                Formula::atom(&own).implies(Formula::exactly_one(atoms())),
                14,
            ),
        ];
        assert_eq!(formula_set.formulas.len(), expected.len());
        for (entry, (formula, line)) in formula_set.formulas.iter().zip(expected) {
            assert!(entry.formula == formula, "the formula at line {line}");
            assert_eq!(entry.origin.requirement, own);
            assert_eq!(entry.origin.line, line);
        }

        CLAUSES.with(|count| count.set(0));
        let mut encoding = Encoding::new(Clauses(B::default()), &formula_set);
        let clauses = CLAUSES.with(std::cell::Cell::get);
        assert!(clauses <= 10 * PARTS, "{clauses} clauses for {PARTS} parts");
        let selectors = encoding.selectors().to_vec();
        let middle = PARTS / 2;
        assert!(holds(&mut encoding, &selectors, &assume(&parts, &[middle])));
        let two = assume(&parts, &[0, PARTS - 1]);
        assert!(!holds(&mut encoding, &selectors, &two));
        assert!(!holds(&mut encoding, &selectors, &assume(&parts, &[])));
        let mut unheld = assume(&parts, &[]);
        unheld.push((own.as_str(), false));
        assert!(holds(&mut encoding, &selectors[1..], &unheld));
        let mut one = assume(&parts, &[middle]);
        one.push((own.as_str(), false));
        assert!(!holds(&mut encoding, &selectors[1..], &one));
    }

    /// The finding of check 1 for the formula `shown` at `line` of [`GREETING`], which
    /// `requirement` holds, beside the conflict's other formulas, each with its line there.
    fn conflict(line: u32, requirement: &str, shown: &str, others: &[(&str, u32)]) -> Finding {
        let others: Vec<String> = others
            .iter()
            .map(|(other, at)| format!("{other} at {GREETING}:{at}"))
            .collect();
        let message = format!("{shown} can't hold together with {}", others.join(", "));
        Finding::error(UNSATISFIABLE, GREETING, line, Some(requirement), message)
    }

    /// A conflict through a composed `exactly_one` shows, in the composition's `<->` and in its
    /// exclusion, the parts that the conflict's other formulas name, and `...` for the parts
    /// that none of them names, so a conflict through a composition of 100,000 parts shows the
    /// two parts it names.
    fn a_conflict_shows_the_parts_it_names<B: Backend + Default>() {
        let two = "EX-0001-002 & EX-0001-003";
        let three = "EX-0001-002 & EX-0001-003 & EX-0001-004";
        let named = ["EX-0001-002", "EX-0001-003", "..."];
        let every = ["EX-0001-002", "EX-0001-003", "EX-0001-004"];
        for (parts, logic, listed) in [(3, two, named), (3, three, every), (PARTS, two, named)] {
            let iff = format!("`(EX-0001-001 <-> ({}))`", listed.join(" | "));
            let exclusion = format!("`(EX-0001-001 -> exactly_one({}))`", listed.join(", "));
            let mut findings = Vec::new();
            check::<Wide<B>>(&config(), &composed(parts, Some(logic)), &mut findings);
            let text = format!("`{}`", parse(logic).unwrap());
            let (iff, exclusion, formula) = (iff.as_str(), exclusion.as_str(), text.as_str());
            let line = u32::try_from(24 + 10 * parts).unwrap();
            let last = id(parts + 2);
            let expected = [
                conflict(14, "EX-0001-001", iff, &[(exclusion, 14), (formula, line)]),
                conflict(14, "EX-0001-001", exclusion, &[(iff, 14), (formula, line)]),
                conflict(line, &last, formula, &[(iff, 14), (exclusion, 14)]),
            ];
            assert_eq!(findings, expected, "{parts} parts, {logic}");
        }
    }

    /// A composition under `exactly_one` at the permissive level doesn't add a formula, so a
    /// later formula of the exclusion's form, at the index its exclusion would have taken, shows
    /// whole in a finding of check 1.
    fn a_permissive_composition_leaves_later_formulas_whole<B: Backend + Default>() {
        let text = |value: &str| Value::String(value.to_owned());
        let rule = "EX-0001-004 -> exactly_one(EX-0001-002, EX-0001-003, EX-0001-005)";
        let both = "EX-0001-002 & EX-0001-003";
        let composition = vec![
            field("id", 10, text(&id(1))),
            field("level", 11, text("MAY")),
            field("compose", 14, text("exactly_one")),
            field("parts", 15, Value::Array(vec![text(&id(2)), text(&id(3))])),
        ];
        let logic = |line: u32, n: usize, formula: &str| {
            let formulas = Value::Array(vec![text(formula)]);
            vec![
                field("id", line, text(&id(n))),
                field("logic", line + 4, formulas),
            ]
        };
        let blocks = [
            (10, composition),
            (20, vec![field("id", 20, text(&id(2)))]),
            (30, vec![field("id", 30, text(&id(3)))]),
            (40, logic(40, 4, rule)),
            (50, logic(50, 5, both)),
        ];
        let requirements = blocks
            .into_iter()
            .map(|(line, fields)| Block { line, fields })
            .collect();
        let mut findings = Vec::new();
        check::<B>(&config(), &set_of(requirements), &mut findings);
        let shown = |formula: &str| format!("`{}`", parse(formula).unwrap());
        let own = shown(&id(4));
        let rule = shown(rule);
        let both = shown(both);
        let (own, rule, both) = (own.as_str(), rule.as_str(), both.as_str());
        let expected = [
            conflict(40, &id(4), own, &[(rule, 44), (both, 54)]),
            conflict(44, &id(4), rule, &[(own, 40), (both, 54)]),
            conflict(54, &id(5), both, &[(own, 40), (rule, 44)]),
        ];
        assert_eq!(findings, expected);
    }

    crate::solver::backend_tests!(
        empty_set,
        a_consistent_result_is_read_from_the_cache,
        a_conflict_is_read_from_the_cache,
        each_backend_keeps_its_own_result,
        one_solve_per_distinct_atom,
        consistent_set,
        conflict_is_minimal,
        conflict_is_one_of_two,
        minimal_from_a_wide_core,
        minimal_from_a_wide_core_of_three,
        vacuous_condition,
        condition_vacuous_through_exactly_one,
        wide_composition,
        a_conflict_shows_the_parts_it_names,
        a_permissive_composition_leaves_later_formulas_whole,
    );
}
