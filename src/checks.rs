//! Checks requirement relations, system boundaries, polarity, and parameter bounds.

use std::collections::{BTreeMap, BTreeSet};

use toml::Value;

use crate::config::Config;
use crate::model::{Block, Set};
use crate::rules::{parse_identifier, RELATION_UNRESOLVED};
use crate::Finding;

/// A relation that crosses from one system to another.
pub const SYSTEM_BOUNDARY: &str = "system-boundary";
/// A relation that doesn't hold a `kind` and a `target`, or whose kind isn't one, and each
/// requirement of a cycle of `supersedes` relations.
pub const RELATION: &str = "relation";
/// A relation's target that doesn't resolve.
pub const RELATION_TARGET: &str = "relation-target";
/// `implies` and `refines` relations that form a cycle.
pub const RELATION_CYCLE: &str = "relation-cycle";
/// A requirement required at the first level whose relations lead to one forbidden at it.
pub const POLARITY_CONFLICT: &str = "polarity-conflict";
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

/// Adds structural, reference, and parameter findings for the requirements.
pub fn check(config: &Config, set: &Set, findings: &mut Vec<Finding>) {
    let mut cx = Context::new(config, set);
    cx.supersede();
    for index in 0..cx.requirements.len() {
        let requirement = cx.requirements[index];
        let held = cx.held.get(requirement.id) == Some(&index);
        // A superseded requirement no longer contributes relations or parameter bounds.
        if held && !cx.superseded.contains(requirement.id) {
            cx.check_requirement(requirement);
        }
    }
    cx.cycles();
    cx.polarity();
    findings.append(&mut cx.found);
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
            superseded: BTreeSet::new(),
            cycle: BTreeMap::new(),
            leads: BTreeMap::new(),
            bounds: BTreeMap::new(),
            kinds: BTreeMap::new(),
            contract_params: BTreeSet::new(),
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

    fn check_requirement(&mut self, r: Requirement<'a>) {
        self.relations(r);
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
            if kind == "conflicts_with" {
                continue;
            }
            self.leads.entry(r.id).or_default().insert(target);
            if kind != "depends_on" {
                self.cycle.entry(r.id).or_default().insert(target);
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

    fn error(&mut self, rule: &str, r: Requirement<'a>, line: u32, message: String) {
        let finding = Finding::error(rule, r.file, line, Some(r.id), message);
        self.found.push(finding);
    }

    fn warning(&mut self, rule: &str, r: Requirement<'a>, line: u32, message: String) {
        let finding = Finding::warning(rule, r.file, line, Some(r.id), message);
        self.found.push(finding);
    }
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

/// The line of the block's field of that key, or of the block where it doesn't hold one.
fn line_of(block: &Block, key: &str) -> u32 {
    block.field(key).map_or(block.line, |field| field.line)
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
