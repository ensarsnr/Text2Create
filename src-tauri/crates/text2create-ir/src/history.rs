//! The previous versions of what a change modified, kept in the history of a
//! project (ADR-0018).

use crate::project::Project;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Parts of the document that are recorded as a whole.
const PARTS: &[&str] = &["format", "domains", "project"];

/// Collections of records that have an `id`.
const COLLECTIONS: &[&str] = &[
    "requirements",
    "entities",
    "artifacts",
    "links",
    "plans",
    "validations",
];

impl Project {
    /// The previous versions of everything in which this project differs
    /// from `before`, as a JSON object for a history entry (ADR-0018). The
    /// state of `before` is rebuilt from this project by replacing what it
    /// lists:
    ///
    /// - `format`, `domains`, and `project` hold their previous value and
    ///   are present only if they changed.
    /// - Each collection (`requirements`, `entities`, `artifacts`, `links`,
    ///   `plans`, `validations`) maps the identifier of every record that
    ///   changed, was created, or was removed to its previous version, or to
    ///   `null` if the record did not exist. It is present only if one did.
    ///
    /// The provenance list is not included: it is append-only, and a state
    /// does not contain it ([`Project::to_state_json`]).
    pub fn previous_versions(&self, before: &Project) -> String {
        let old = to_value(before);
        let new = to_value(self);
        let mut previous = Map::new();
        for &part in PARTS {
            if old[part] != new[part] {
                previous.insert(part.to_owned(), old[part].clone());
            }
        }
        for &collection in COLLECTIONS {
            let (old, new) = (by_id(&old[collection]), by_id(&new[collection]));
            let mut changed = BTreeMap::new();
            for (&id, &record) in &new {
                if old.get(id) != Some(&record) {
                    changed.insert(id, old.get(id).map_or(Value::Null, |&r| r.clone()));
                }
            }
            for (&id, &record) in &old {
                if !new.contains_key(id) {
                    changed.insert(id, record.clone());
                }
            }
            if !changed.is_empty() {
                let changed = changed
                    .into_iter()
                    .map(|(id, record)| (id.to_owned(), record))
                    .collect();
                previous.insert(collection.to_owned(), Value::Object(changed));
            }
        }
        serde_json::to_string(&Value::Object(previous)).expect("JSON values always serialize")
    }
}

fn to_value(project: &Project) -> Value {
    serde_json::to_value(project.document()).expect("Project IR types always serialize to JSON")
}

/// The records of a collection by identifier.
fn by_id(records: &Value) -> BTreeMap<&str, &Value> {
    records
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| Some((record.get("id")?.as_str()?, record)))
        .collect()
}
