use std::collections::HashSet;

use super::ax::{Element, Observation, domain};
use super::unicode::{case_fold, decimal, whitespace, word};
use crate::{Error, Result};

pub const WEIGHTS: [[f64; 6]; 2] = [
    [
        -8.759535, 8.704011, 6.443163, -0.100501, 9.091688, -0.376939,
    ],
    [-16.000498, 7.844124, 3.732709, -0.762678, 7.47961, 9.709061],
];

const SUFFIX: &str = " Use one press #N per turn. Check all requested settings before done.";
const NEGATIONS: [&str; 8] = [
    "no", "not", "never", "without", "disable", "exclude", "hide", "off",
];

pub(super) fn parse_task(task: &str) -> Result<Vec<(&str, &str)>> {
    const UNSUPPORTED: Error = Error("Unsupported setting task");
    let parts = task.strip_suffix(SUFFIX).unwrap_or(task).split(" then ");
    let mut goals = Vec::new();
    let mut names = HashSet::new();
    for part in parts {
        let (name, value) = part
            .strip_prefix("Set \"")
            .and_then(|part| part.split_once("\" to "))
            .ok_or(UNSUPPORTED)?;
        if !(1..=120).contains(&name.chars().count())
            || name.contains(['"', '\n'])
            || !["on", "off", "ascending", "descending"].contains(&value)
            || goals.len() >= 6
        {
            return Err(UNSUPPORTED);
        }
        if !names.insert(case_fold(name)) {
            return Err(Error("Conflicting settings"));
        }
        goals.push((name, value));
    }
    Ok(goals)
}

fn tokens(folded: &str) -> HashSet<&str> {
    folded
        .split(|ch| !word(ch))
        .filter(|part| !part.is_empty())
        .collect()
}

fn features_from_sets(goal: &HashSet<&str>, label: &HashSet<&str>, satisfied: bool) -> [f64; 6] {
    let shared = goal.intersection(label).count() as f64;
    [
        1.0,
        f64::from(goal == label),
        shared / goal.len().max(1) as f64,
        shared / label.len().max(1) as f64,
        f64::from(goal.len() < label.len() && goal.is_subset(label)),
        f64::from(satisfied),
    ]
}

pub fn classifier_features(goal: &str, label: &str, current: &str, wanted: &str) -> [f64; 6] {
    features_from_sets(
        &tokens(&case_fold(goal)),
        &tokens(&case_fold(label)),
        current == wanted,
    )
}

pub fn classifier_scores(features: [f64; 6]) -> [f64; 2] {
    WEIGHTS.map(|weights| {
        let sum: f64 = weights
            .iter()
            .zip(features)
            .map(|(weight, value)| weight * value)
            .sum();
        1.0 / (1.0 + (-sum).exp())
    })
}

#[derive(Debug)]
pub(super) struct Grounded<'a> {
    pub(super) element: &'a Element,
    pub(super) current: &'a str,
    pub(super) wanted: &'a str,
}

pub(super) fn ground<'a>(task: &'a str, observation: &'a Observation) -> Result<Vec<Grounded<'a>>> {
    if observation.table.elements.is_empty() || !observation.is_bound() {
        return Err(Error("Incomplete observation"));
    }
    let mut used = HashSet::new();
    let mut grounded = Vec::new();
    for (goal, wanted) in parse_task(task)? {
        let folded = case_fold(goal);
        let goal = tokens(&folded);
        let mut candidates = Vec::new();
        for element in &observation.table.elements {
            if !domain(&element.role).contains(&wanted) {
                continue;
            }
            let folded = case_fold(element.name());
            let label = tokens(&folded);
            if goal.is_empty() || !goal.is_subset(&label) {
                continue;
            }
            if label
                .difference(&goal)
                .any(|token| NEGATIONS.contains(token))
            {
                return Err(Error("Ambiguous polarity"));
            }
            let current = match (element.role.as_str(), element.value()) {
                ("AXCheckBox", Some("1")) => Some("on"),
                ("AXCheckBox", Some("0")) => Some("off"),
                (_, value) => value,
            };
            let features = features_from_sets(&goal, &label, current == Some(wanted));
            candidates.push((element, current, classifier_scores(features)));
        }
        let [(element, Some(current), [matched, satisfied])] = candidates.as_slice() else {
            if candidates.len() == 1 {
                return Err(Error("Unverified setting"));
            }
            return Err(Error("Missing or ambiguous setting"));
        };
        if !used.insert(element.handle)
            || *matched < 0.8
            || !domain(&element.role).contains(current)
            || !element.enabled
            || (*satisfied >= 0.5) != (*current == wanted)
        {
            return Err(Error("Unverified setting"));
        }
        grounded.push(Grounded {
            element,
            current,
            wanted,
        });
    }
    Ok(grounded)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PressCommand {
    pub(super) table: String,
    pub(super) element: Element,
}

impl PressCommand {
    pub fn handle(&self) -> i32 {
        self.element.handle
    }
}

fn trim(value: &str) -> &str {
    value.trim_matches(whitespace)
}

fn remove_prefix(line: &str) -> &str {
    let bullet_removed = line.trim_start_matches(['-', '*', '•', '>']);
    if bullet_removed.len() != line.len() {
        return trim(bullet_removed);
    }
    let after_number = line.trim_start_matches(|ch| decimal(ch).is_some());
    if after_number.len() != line.len()
        && let Some(after_punctuation) = after_number.strip_prefix(['.', ')'])
        && after_punctuation.starts_with(whitespace)
    {
        return trim(after_punctuation);
    }
    line.trim_start_matches('`')
}

/// Parse the table-bound element-press subset of the controller command grammar.
pub fn parse_press(line: &str, observation: &Observation) -> Result<PressCommand> {
    const INVALID: Error = Error("Invalid table-bound element press");
    // Smart quote replacement cannot affect an element press, whose grammar accepts no quoted arguments.
    let line = trim(remove_prefix(trim(line)).trim_end_matches('`'));
    if line.contains('\n') {
        return Err(INVALID);
    }
    let rest = line.trim_start_matches(|ch: char| ch.is_ascii_alphabetic() || ch == '_');
    let verb = &line[..line.len() - rest.len()];
    if !["press", "click", "key", "hotkey", "keypress"]
        .iter()
        .any(|name| verb.eq_ignore_ascii_case(name))
    {
        return Err(INVALID);
    }
    let rest = if let Some(args) = rest.strip_prefix('(') {
        trim(args.strip_suffix(';').unwrap_or(args))
            .strip_suffix(')')
            .ok_or(INVALID)?
    } else {
        rest
    };
    let digits = trim(rest).strip_prefix('#').ok_or(INVALID)?;
    let mut handle = 0;
    let mut count = 0;
    for ch in digits.chars() {
        handle = handle * 10 + decimal(ch).ok_or(INVALID)? as i32;
        count += 1;
        if count > 6 {
            return Err(INVALID);
        }
    }
    if !(1..=100_000).contains(&handle) {
        return Err(INVALID);
    }
    let element = observation
        .element(handle)
        .filter(|el| el.enabled)
        .ok_or(INVALID)?
        .clone();
    Ok(PressCommand {
        table: observation.table.id.clone(),
        element,
    })
}
