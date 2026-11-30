//! What a history entry records (ADR-0018): the previous versions of what a
//! change modified, the state without the provenance list, and the change
//! set as JSON.

mod common;

use common::{EXAMPLE, Harness, changes, digest, id, model, read, user};
use serde_json::{Value, json};
use text2create_ir::change::ChangeSet;
use text2create_ir::source::Source;
use text2create_ir::{LoadError, PreviousRevisions, Project, Rule, StateError, WriteEnv};

const COLLECTIONS: &[&str] = &[
    "requirements",
    "entities",
    "artifacts",
    "links",
    "plans",
    "validations",
];

/// A state with the records of every collection ordered by identifier.
fn normalized(state: &str) -> Value {
    let mut state: Value = serde_json::from_str(state).unwrap();
    for collection in COLLECTIONS {
        state[collection]
            .as_array_mut()
            .unwrap()
            .sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    }
    state
}

/// Rebuilds the state before a change from the state after it, as ADR-0018
/// describes: parts are replaced, changed records get their previous
/// version, and records that did not exist are removed.
fn undo(after: &Project, previous: &str) -> Value {
    let mut state: Value = serde_json::from_str(&after.to_state_json()).unwrap();
    let previous: Value = serde_json::from_str(previous).unwrap();
    for (key, old) in previous.as_object().unwrap() {
        if COLLECTIONS.contains(&key.as_str()) {
            let records = state[key].as_array_mut().unwrap();
            for (id, old) in old.as_object().unwrap() {
                records.retain(|r| r["id"] != *id);
                if !old.is_null() {
                    records.push(old.clone());
                }
            }
        } else {
            state[key] = old.clone();
        }
    }
    normalized(&state.to_string())
}

fn keys(previous: &str) -> Vec<String> {
    let previous: Value = serde_json::from_str(previous).unwrap();
    let mut keys: Vec<String> = previous.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn previous_versions_rebuild_the_state_before_each_change() {
    let mut h = Harness::example();
    let steps: Vec<(Source, Value, &[&str])> = vec![
        (
            user(),
            json!([{"op": "set_project_info", "name": "Renamed", "description": null}]),
            &["project"],
        ),
        (
            user(),
            json!([{"op": "edit_requirement", "requirement": {"id": id("req", 14)},
                "kind": "constraint", "priority": "should", "title": "Edited",
                "statement": "Edited.", "origin": {"type": "user", "quote": "Edit it."},
                "acceptance": []}]),
            &["requirements"],
        ),
        (
            model(),
            json!([
                {"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
                 "title": "New", "statement": "New.",
                 "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []},
                {"op": "add_link", "kind": "core.refines", "from": {"temp": "n"},
                 "to": {"id": id("req", 11)}}
            ]),
            &["links", "requirements"],
        ),
        (
            user(),
            json!([{"op": "record_artifact_content", "artifact": {"id": id("art", 31)},
                "digest": digest('e'), "size_bytes": 9}]),
            &["artifacts"],
        ),
    ];
    for (source, operations, changed) in steps {
        let before = h.project.clone();
        h.ok(&source, operations);
        let previous = h.project.previous_versions(&before);
        assert_eq!(keys(&previous), *changed);
        assert_eq!(
            undo(&h.project, &previous),
            normalized(&before.to_state_json())
        );
    }
    // Nothing changed: nothing is listed.
    assert_eq!(h.project.previous_versions(&h.project.clone()), "{}");
}

#[test]
fn a_created_record_is_listed_as_not_existing() {
    let mut h = Harness::example();
    let before = h.project.clone();
    let applied = h.ok(
        &model(),
        json!([{"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
            "title": "New", "statement": "New.",
            "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []},
            {"op": "add_link", "kind": "core.refines", "from": {"temp": "n"},
             "to": {"id": id("req", 11)}}]),
    );
    let created = applied.temps[&"n".to_owned().try_into().unwrap()].to_string();
    let previous: Value = serde_json::from_str(&h.project.previous_versions(&before)).unwrap();
    assert_eq!(previous["requirements"], json!({ created: null }));
}

#[test]
fn records_removed_by_a_restore_are_listed_with_their_previous_version() {
    let mut h = Harness::example();
    let fixture = Project::load(&read(EXAMPLE), &h.registry).unwrap();
    h.ok(
        &model(),
        json!([{"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
            "title": "New", "statement": "New.",
            "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []},
            {"op": "add_link", "kind": "core.refines", "from": {"temp": "n"},
             "to": {"id": id("req", 11)}}]),
    );
    let before = h.project.clone();
    // The state as a history entry records it is accepted as a restore target.
    let mut env = WriteEnv {
        registry: &h.registry,
        clock: &mut h.clock,
        ids: &mut h.ids,
    };
    h.project
        .restore(
            &Source::user_restore(fixture.document().provenance[0].id),
            fixture.to_state_json().as_bytes(),
            &PreviousRevisions::new(),
            &mut env,
        )
        .unwrap();
    let previous = h.project.previous_versions(&before);
    let parsed: Value = serde_json::from_str(&previous).unwrap();
    let added = before
        .document()
        .requirements
        .iter()
        .find(|r| !fixture.document().requirements.iter().any(|f| f.id == r.id));
    let added = added.unwrap().id.to_string();
    assert!(!parsed["requirements"][&added].is_null());
    assert_eq!(
        undo(&h.project, &previous),
        normalized(&before.to_state_json())
    );
}

#[test]
fn the_state_is_the_canonical_document_without_its_provenance_list() {
    let h = Harness::example();
    let state = h.project.to_state_json();
    let mut document: Value = serde_json::from_str(&h.canonical()).unwrap();
    assert_ne!(document["provenance"], json!([]));
    document["provenance"] = json!([]);
    assert_eq!(serde_json::from_str::<Value>(&state).unwrap(), document);
    // Canonical: two-space indentation and one trailing newline, like the document.
    assert!(state.ends_with("}\n") && state.starts_with("{\n  \""));
    assert_eq!(state, h.project.clone().to_state_json());
}

#[test]
fn a_change_set_is_read_back_from_its_json() {
    let set = changes(json!([
        {"op": "set_project_info", "name": "First", "description": null},
        {"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
         "title": "New", "statement": "New.",
         "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []}
    ]));
    assert_eq!(ChangeSet::from_json(set.to_json().as_bytes()).unwrap(), set);
}

/// Undoes the change from `before` to `after` with `Project::state_before`.
fn state_before(h: &Harness, before: &Project, after: &Project) -> String {
    let state = Project::state_before(
        after.to_state_json().as_bytes(),
        after.previous_versions(before).as_bytes(),
        &h.registry,
    )
    .unwrap();
    assert_eq!(state, before.to_state_json(), "not the exact earlier state");
    state
}

#[test]
fn the_state_before_a_change_is_rebuilt_exactly() {
    let mut h = Harness::example();
    let fixture = h.project.clone();
    let steps = [
        (
            user(),
            json!([{"op": "set_project_info", "name": "Renamed", "description": null}]),
        ),
        (
            model(),
            json!([
                {"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
                 "title": "New", "statement": "New.",
                 "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []},
                {"op": "add_link", "kind": "core.refines", "from": {"temp": "n"},
                 "to": {"id": id("req", 11)}},
                {"op": "record_artifact_content", "artifact": {"id": id("art", 31)},
                 "digest": digest('e'), "size_bytes": 9}
            ]),
        ),
    ];
    for (source, operations) in steps {
        let before = h.project.clone();
        h.ok(&source, operations);
        let state = state_before(&h, &before, &h.project);
        h.project
            .check_state(state.as_bytes(), &h.registry)
            .unwrap();
    }

    // A restore removed records: they return.
    let before = h.project.clone();
    let mut env = WriteEnv {
        registry: &h.registry,
        clock: &mut h.clock,
        ids: &mut h.ids,
    };
    h.project
        .restore(
            &Source::user_restore(fixture.document().provenance[0].id),
            fixture.to_state_json().as_bytes(),
            &PreviousRevisions::new(),
            &mut env,
        )
        .unwrap();
    let state = state_before(&h, &before, &h.project);
    h.project
        .check_state(state.as_bytes(), &h.registry)
        .unwrap();
}

#[test]
fn previous_versions_that_do_not_fit_are_rejected() {
    let h = Harness::example();
    let state = h.project.to_state_json();
    let undo = |previous: &str| {
        Project::state_before(state.as_bytes(), previous.as_bytes(), &h.registry).unwrap_err()
    };
    for previous in [
        "",
        "[]",
        "{\"a\": 1, \"a\": 2}",
        r#"{"provenance": []}"#,
        r#"{"unknown": 1}"#,
        r#"{"requirements": []}"#,
        r#"{"requirements": {"x": 1}}"#,
        r#"{"requirements": {"x": {"id": "y"}}}"#,
    ] {
        assert!(
            matches!(undo(previous), StateError::Previous(_)),
            "{previous}"
        );
    }
    // A record listed as created must be in the state.
    let created = format!(r#"{{"requirements": {{"{}": null}}}}"#, id("req", 19));
    assert!(matches!(undo(&created), StateError::Previous(_)));
    // A previous value that is not valid in the document.
    assert!(matches!(
        undo(r#"{"project": {"name": "No identifier"}}"#),
        StateError::State(LoadError::Schema { .. })
    ));
    // The state itself must be a state.
    assert!(matches!(
        Project::state_before(b"{}", b"{}", &h.registry),
        Err(StateError::State(_))
    ));
}

#[test]
fn a_state_is_checked_with_the_provenance_records_of_the_project() {
    let h = Harness::example();
    let state = h.project.to_state_json();
    h.project
        .check_state(state.as_bytes(), &h.registry)
        .unwrap();
    let mut value: Value = serde_json::from_str(&state).unwrap();
    value["links"][0]["to"] = json!(id("req", 19));
    let error = h
        .project
        .check_state(value.to_string().as_bytes(), &h.registry)
        .unwrap_err();
    assert!(
        matches!(&error, LoadError::Invariant(e) if e.rule == Rule::ReferenceResolves),
        "{error}"
    );
}
