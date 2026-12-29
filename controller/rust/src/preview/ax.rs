use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value};

use super::unicode::{clean_text, printable};
use crate::{Error, Result};

pub(super) const MAX_ELEMENTS: usize = 150;
pub(super) const MAX_TEXT: usize = 200;
const TEXT_KEYS: &[&str] = &[
    "title",
    "label",
    "placeholder",
    "id",
    "value",
    "help",
    "ancestor",
    "dialog",
];

pub(super) fn domain(role: &str) -> &'static [&'static str] {
    match role {
        "AXCheckBox" => &["on", "off"],
        "AXCell" => &["ascending", "descending", "none"],
        _ => &[],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub(super) handle: i32,
    pub(super) role: String,
    pub(super) bounds: [i32; 4],
    pub(super) text: Map<String, Value>,
    pub(super) enabled: bool,
    pub(super) layer: Option<String>,
}

impl Element {
    pub fn name(&self) -> &str {
        ["title", "label", "placeholder", "help", "id"]
            .into_iter()
            .find_map(|key| self.text.get(key).and_then(Value::as_str))
            .unwrap_or("")
    }

    pub fn value(&self) -> Option<&str> {
        self.text.get("value").and_then(Value::as_str)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Frame {
    pub(super) seq: i32,
    pub(super) size: [i32; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub(super) id: String,
    pub(super) frame: Frame,
    pub(super) elements: Vec<Element>,
}

/// A host-projected frame and element table, kept immutable across decisions.
/// Clones share exact identity. A new projection always produces new identity.
#[derive(Clone, Debug)]
pub struct Observation {
    pub(super) frame: Arc<Frame>,
    pub(super) table: Arc<Table>,
}

impl Observation {
    pub fn element(&self, handle: i32) -> Option<&Element> {
        self.table.elements.iter().find(|row| row.handle == handle)
    }

    pub(super) fn identical(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.frame, &other.frame) && Arc::ptr_eq(&self.table, &other.table)
    }

    pub(super) fn is_bound(&self) -> bool {
        self.frame.as_ref() == &self.table.frame && self.frame.seq > 0
    }
}

fn int(value: &Value) -> Option<i32> {
    value.as_i64()?.try_into().ok()
}

fn pair(value: &Value) -> Option<[i32; 2]> {
    let fields = value.as_array()?;
    if fields.len() != 2 {
        return None;
    }
    Some([int(&fields[0])?, int(&fields[1])?])
}

/// Parse an already-scoped Freefall ax.elements payload.
pub fn freefall_ax(payload: &Value) -> Result<Observation> {
    const INVALID: Error = Error("A complete frame-bound settings table is required");
    let id = payload["table"].as_str().ok_or(INVALID)?;
    let seq = int(&payload["frame_seq"]).ok_or(INVALID)?;
    let size = pair(&payload["frame"]).ok_or(INVALID)?;
    let rows = payload["elements"].as_array().ok_or(INVALID)?;
    if id.is_empty()
        || id.chars().count() > 64
        || !id.chars().all(printable)
        || seq < 1
        || size.iter().any(|dimension| *dimension <= 0)
        || rows.is_empty()
        || rows.len() > MAX_ELEMENTS
        || payload["truncated"] == Value::Bool(true)
    {
        return Err(INVALID);
    }
    let mut handles = BTreeSet::new();
    let mut elements = Vec::with_capacity(rows.len());
    for row in rows {
        let handle = int(&row["n"]).ok_or(INVALID)?;
        let [x, y, w, h] = ["x", "y", "w", "h"].map(|key| int(&row[key]));
        let bounds = [
            x.ok_or(INVALID)?,
            y.ok_or(INVALID)?,
            w.ok_or(INVALID)?,
            h.ok_or(INVALID)?,
        ];
        let [x, y, w, h] = bounds.map(i64::from);
        let role = clean_text(row["role"].as_str().ok_or(INVALID)?, MAX_TEXT);
        if handle < 1
            || !handles.insert(handle)
            || w <= 0
            || h <= 0
            || !(0..i64::from(size[0])).contains(&(x + w / 2))
            || !(0..i64::from(size[1])).contains(&(y + h / 2))
            || domain(&role).is_empty()
        {
            return Err(INVALID);
        }
        let text = TEXT_KEYS
            .iter()
            .filter_map(|&key| {
                let value = clean_text(row[key].as_str()?, MAX_TEXT);
                (!value.is_empty()).then(|| (key.to_owned(), Value::String(value)))
            })
            .collect();
        let layer = row["layer"]
            .as_str()
            .filter(|layer| ["menu", "popover", "sheet", "dialog"].contains(layer))
            .map(str::to_owned);
        elements.push(Element {
            handle,
            role,
            bounds,
            text,
            enabled: row["enabled"] != Value::Bool(false),
            layer,
        });
    }
    let frame = Frame { seq, size };
    let table = Table {
        id: id.to_owned(),
        frame: frame.clone(),
        elements,
    };
    Ok(Observation {
        frame: Arc::new(frame),
        table: Arc::new(table),
    })
}

/// Project a host-selected Hermes AX CaptureResult in its serialized shape.
/// The caller authenticates the capture and supplies frame and table identifiers.
pub fn hermes_ax(capture: &Value, frame_seq: i32, table_id: &str) -> Result<Observation> {
    const INVALID: Error = Error("A complete AX capture is required");
    let limit = capture["ax_max_elements"].as_u64().ok_or(INVALID)?;
    let elements = capture["elements"].as_array().ok_or(INVALID)?;
    if capture["mode"] != "ax"
        || elements.len() > MAX_ELEMENTS
        || (limit != 0 && elements.len() as u64 >= limit)
    {
        return Err(INVALID);
    }
    let mut seen_tokens = HashSet::new();
    let mut rows = Vec::with_capacity(elements.len());
    for element in elements {
        const INCOMPLETE: Error = Error("Incomplete or ambiguous AX setting");
        let token = element["element_token"].as_str().ok_or(INCOMPLETE)?;
        let role = element["role"].as_str().ok_or(INCOMPLETE)?;
        let label = element["label"].as_str().ok_or(INCOMPLETE)?;
        let enabled = element["attributes"]["enabled"]
            .as_bool()
            .ok_or(INCOMPLETE)?;
        let value = element["attributes"]["value"].as_str().ok_or(INCOMPLETE)?;
        let bounds = element["bounds"]
            .as_array()
            .filter(|bounds| bounds.len() == 4)
            .ok_or(INCOMPLETE)?;
        if token.is_empty()
            || !seen_tokens.insert(token)
            || label.trim_matches(super::unicode::whitespace).is_empty()
            || !domain(role).contains(&value)
        {
            return Err(INCOMPLETE);
        }
        rows.push(serde_json::json!({
            "n": element["index"], "title": label, "role": role,
            "x": bounds[0], "y": bounds[1], "w": bounds[2], "h": bounds[3],
            "enabled": enabled, "value": value
        }));
    }
    freefall_ax(&serde_json::json!({
        "table": table_id, "frame_seq": frame_seq,
        "frame": [capture["width"], capture["height"]], "elements": rows
    }))
}
