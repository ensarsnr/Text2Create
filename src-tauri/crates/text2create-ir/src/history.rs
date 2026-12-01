//! The previous versions of what a change modified, kept in the history of a
//! project (ADR-0018).

use crate::domain::DomainRegistry;
use crate::project::{LoadError, Project, parse_document};
use crate::strict;
use crate::write::sort;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Why the state before a change could not be rebuilt.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// The given state, or the state after undoing the change, is not a
    /// state of a project that this build can read.
    #[error("invalid state: {0}")]
    State(#[source] LoadError),
    /// The previous versions are not structured like the output of
    /// [`Project::previous_versions`], or do not fit the state.
    #[error("invalid previous versions: {0}")]
    Previous(String),
}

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

impl Project {
    /// Rebuilds the state before a change from the state after it (both as
    /// [`Project::to_state_json`] produces them) and the previous versions
    /// that [`Project::previous_versions`] recorded for the change
    /// (ADR-0018). `format`, `domains`, and `project` get their previous
    /// value; each listed record gets its previous version, or is removed if
    /// it did not exist before. The provenance list is not changed. Returns
    /// the rebuilt state in canonical form, so that its digest can be
    /// compared with the one recorded for it. Performs no I/O and does not
    /// check the invariants; see [`Project::check_state`].
    pub fn state_before(
        state: &[u8],
        previous: &[u8],
        registry: &DomainRegistry,
    ) -> Result<String, StateError> {
        let invalid = |message: String| Err(StateError::Previous(message));
        let previous = strict::parse(previous).map_err(|e| StateError::Previous(e.to_string()))?;
        let Value::Object(previous) = previous else {
            return invalid("not a JSON object".to_owned());
        };
        let document = parse_document(state, registry).map_err(StateError::State)?;
        let mut state =
            serde_json::to_value(&document).expect("Project IR types always serialize to JSON");
        for (key, old) in previous {
            if PARTS.contains(&key.as_str()) {
                state[&key] = old;
                continue;
            }
            if !COLLECTIONS.contains(&key.as_str()) {
                return invalid(format!("unexpected key `{key}`"));
            }
            let Value::Object(changed) = old else {
                return invalid(format!("`{key}` is not an object"));
            };
            let records = state[&key]
                .as_array_mut()
                .expect("collections serialize as arrays");
            for (id, record) in changed {
                let position = records
                    .iter()
                    .position(|r| r.get("id").and_then(Value::as_str) == Some(id.as_str()));
                match (record, position) {
                    (Value::Null, Some(index)) => {
                        records.remove(index);
                    }
                    (Value::Null, None) => {
                        return invalid(format!(
                            "`{key}` lists `{id}` as created, but the state does not contain it"
                        ));
                    }
                    (record @ Value::Object(_), position) => {
                        if record.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                            return invalid(format!(
                                "the previous version of `{id}` in `{key}` has another identifier"
                            ));
                        }
                        match position {
                            Some(index) => records[index] = record,
                            None => records.push(record),
                        }
                    }
                    _ => {
                        return invalid(format!(
                            "the previous version of `{id}` in `{key}` is not an object or null"
                        ));
                    }
                }
            }
        }
        // Typed parsing and sorting give the canonical form.
        let bytes = serde_json::to_vec(&state).expect("JSON values always serialize");
        let mut document = parse_document(&bytes, registry).map_err(StateError::State)?;
        sort(&mut document);
        Ok(Project { document }.to_canonical_json())
    }

    /// Checks a state with the complete loading pipeline. A state has no
    /// provenance list, so it is checked with the provenance records of this
    /// project, which keeps every record an earlier state references
    /// (provenance is append-only).
    pub fn check_state(&self, state: &[u8], registry: &DomainRegistry) -> Result<(), LoadError> {
        let mut document = parse_document(state, registry)?;
        document.provenance = self.document().provenance.clone();
        let candidate = Project { document };
        Project::load(candidate.to_canonical_json().as_bytes(), registry).map(|_| ())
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
