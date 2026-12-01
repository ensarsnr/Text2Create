//! Restoring an earlier state (ADR-0018): content, provenance and revisions
//! including their limit, `user`-owned artifacts, permissions, and rejected
//! targets. Every rejection
//! is checked to leave the project byte-identical (see `restore`).

mod common;

use common::{EXAMPLE, Harness, digest, id, model, read, system, text, tool, user};
use serde_json::{Value, json};
use text2create_ir::ids::LinkId;
use text2create_ir::ids::{ArtifactId, EntityId, ProvenanceId, RecordRef, RequirementId};
use text2create_ir::model::{Activity, Actor, Artifact, RecordProvenance};
use text2create_ir::source::Source;
use text2create_ir::{
    KeptArtifact, KeptTarget, LoadError, PreviousRevisions, Project, RestoreError, Rule,
    StateError, WriteEnv, WriteErrorKind,
};

fn by_id(prefix: &str, n: u32) -> Value {
    json!({"id": id(prefix, n)})
}

/// The state of a project as the store rebuilds it from the history: its
/// canonical JSON with an empty provenance list.
fn state(project: &Project) -> Vec<u8> {
    let mut value: Value = serde_json::from_str(&project.to_canonical_json()).unwrap();
    value["provenance"] = json!([]);
    serde_json::to_vec_pretty(&value).unwrap()
}

/// A state as a JSON value, to build invalid targets.
fn state_value(project: &Project) -> Value {
    serde_json::from_slice(&state(project)).unwrap()
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(value).unwrap()
}

/// The content of a project: everything except provenance, optionally
/// without its `user`-owned artifacts.
fn content(state: &[u8], with_user_artifacts: bool) -> Value {
    let mut value: Value = serde_json::from_slice(state).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("provenance");
    object["project"]
        .as_object_mut()
        .unwrap()
        .remove("provenance");
    for collection in ["requirements", "entities", "artifacts", "links", "plans"] {
        let records = object[collection].as_array_mut().unwrap();
        if collection == "artifacts" && !with_user_artifacts {
            records.retain(|a| a["ownership"] != "user");
        }
        for record in records {
            record.as_object_mut().unwrap().remove("provenance");
        }
    }
    value
}

fn provenance_of(project: &Project, record: &str) -> RecordProvenance {
    let document = project.document();
    let record = record.to_owned();
    let matches = |id: &dyn std::fmt::Display| id.to_string() == record;
    if matches(&document.project.id) {
        return document.project.provenance.clone();
    }
    document
        .requirements
        .iter()
        .find(|r| matches(&r.id))
        .map(|r| &r.provenance)
        .or_else(|| {
            document
                .entities
                .iter()
                .find(|r| matches(&r.id))
                .map(|r| &r.provenance)
        })
        .or_else(|| {
            document
                .artifacts
                .iter()
                .find(|r| matches(&r.id))
                .map(|r| &r.provenance)
        })
        .or_else(|| {
            document
                .links
                .iter()
                .find(|r| matches(&r.id))
                .map(|r| &r.provenance)
        })
        .or_else(|| {
            document
                .plans
                .iter()
                .find(|r| matches(&r.id))
                .map(|r| &r.provenance)
        })
        .unwrap_or_else(|| panic!("no record `{record}`"))
        .clone()
}

fn artifact(project: &Project, id: ArtifactId) -> Option<&Artifact> {
    project.document().artifacts.iter().find(|a| a.id == id)
}

/// Restores `target`. A failure must leave the project byte-identical; a
/// success must keep every provenance record, add exactly one restore
/// record by the user, and produce a loadable project.
fn restore(
    h: &mut Harness,
    source: &Source,
    target: &[u8],
    previous: &PreviousRevisions,
) -> Result<ProvenanceId, RestoreError> {
    let before = h.project.clone();
    let canonical = h.canonical();
    let mut env = WriteEnv {
        registry: &h.registry,
        clock: &mut h.clock,
        ids: &mut h.ids,
    };
    let result = h.project.restore(source, target, previous, &mut env);
    match &result {
        Err(_) => assert_eq!(
            h.canonical(),
            canonical,
            "a failed restore changed the project"
        ),
        Ok(provenance) => {
            let old = &before.document().provenance;
            let new = &h.project.document().provenance;
            assert!(
                old.iter().all(|p| new.contains(p)),
                "a provenance record was lost"
            );
            assert_eq!(new.len(), old.len() + 1);
            let record = new.iter().find(|p| p.id == *provenance).unwrap();
            assert_eq!(record.actor, Actor::User {});
            assert_eq!(record.activity, *source.activity());
            assert!(record.inputs.is_empty() && record.model.is_none());
            let reloaded = Project::load(h.canonical().as_bytes(), &h.registry)
                .expect("a restored project must pass the loading pipeline");
            assert_eq!(reloaded, h.project);
        }
    }
    result
}

/// Restores the state recorded by `provenance` and expects success.
#[track_caller]
fn restored(h: &mut Harness, provenance: ProvenanceId, target: &[u8]) -> ProvenanceId {
    restore(
        h,
        &Source::user_restore(provenance),
        target,
        &PreviousRevisions::new(),
    )
    .unwrap_or_else(|error| panic!("restore rejected: {error}"))
}

/// Restores and expects a rejection.
#[track_caller]
fn rejected(h: &mut Harness, provenance: ProvenanceId, target: &[u8]) -> RestoreError {
    restore(
        h,
        &Source::user_restore(provenance),
        target,
        &PreviousRevisions::new(),
    )
    .expect_err("expected the restore to be rejected")
}

fn new_requirement(temp: &str) -> Value {
    json!({
        "op": "add_requirement", "temp": temp, "kind": "functional", "priority": "must",
        "title": "Report lists every bracket", "statement": "The report lists every bracket.",
        "origin": {"type": "inferred", "rationale": "Completeness."}, "acceptance": []
    })
}

/// A link that uses the temporary reference of a new requirement.
fn refines(temp: &str) -> Value {
    json!({"op": "add_link", "kind": "core.refines", "from": {"temp": temp}, "to": by_id("req", 11)})
}

/// The example project after several changes. `target` is the state after
/// the first change, recorded by `first`.
struct Scenario {
    h: Harness,
    first: ProvenanceId,
    target: Vec<u8>,
    target_project: Project,
    added_requirement: RequirementId,
    added_artifact: ArtifactId,
    user_artifact: ArtifactId,
}

fn scenario() -> Scenario {
    let mut h = Harness::example();
    let first = h
        .ok(
            &user(),
            json!([{"op": "set_project_info", "name": "Step one", "description": null}]),
        )
        .provenance;
    let target = state(&h.project);
    let target_project = h.project.clone();

    // Edit existing records, and add a requirement, a generated artifact
    // with a link, and a user-owned artifact.
    h.ok(
        &user(),
        json!([
            {"op": "edit_requirement", "requirement": by_id("req", 14), "kind": "constraint",
             "priority": "should", "title": "Edited title", "statement": "Edited statement.",
             "origin": {"type": "user", "quote": "Edit it."}, "acceptance": ["Edited."]},
            {"op": "edit_entity", "entity": by_id("ent", 22), "name": "Right bracket v2",
             "data": {"label": "Right bracket", "size": 14, "tolerance": null}}
        ]),
    );
    let applied = h.ok(&model(), json!([new_requirement("n"), refines("n"),
        {"op": "add_artifact", "temp": "a", "kind": "example.report", "path": "out/new.txt",
         "ownership": "generated"},
        {"op": "add_link", "kind": "core.describes", "from": {"temp": "a"}, "to": by_id("ent", 21)}]));
    let added_requirement = match applied.temps[&"n".to_owned().try_into().unwrap()] {
        RecordRef::Requirement(id) => id,
        _ => unreachable!(),
    };
    let added_artifact = match applied.temps[&"a".to_owned().try_into().unwrap()] {
        RecordRef::Artifact(id) => id,
        _ => unreachable!(),
    };
    let applied = h.ok(
        &user(),
        json!([
            {"op": "add_artifact", "temp": "u", "kind": "core.document", "path": "notes/user.md",
             "ownership": "user"},
            {"op": "record_artifact_content", "artifact": {"temp": "u"}, "digest": digest('c'),
             "size_bytes": 7},
            // The existing user-owned artifact gets new content.
            {"op": "record_artifact_content", "artifact": by_id("art", 31), "digest": digest('e'),
             "size_bytes": 9}
        ]),
    );
    let user_artifact = match applied.temps[&"u".to_owned().try_into().unwrap()] {
        RecordRef::Artifact(id) => id,
        _ => unreachable!(),
    };
    h.ok(
        &user(),
        json!([{"op": "set_project_info", "name": "Step five", "description": "Later."}]),
    );
    Scenario {
        h,
        first,
        target,
        target_project,
        added_requirement,
        added_artifact,
        user_artifact,
    }
}

#[test]
fn a_project_returns_to_an_earlier_state_after_several_changes() {
    let mut s = scenario();
    let before = s.h.project.clone();
    let restore = restored(&mut s.h, s.first, &s.target);
    let project = &s.h.project;
    let document = project.document();

    // Everything except the user-owned artifacts has the content of the target.
    assert_eq!(content(&state(project), false), content(&s.target, false));
    assert_eq!(document.project.name.as_str(), "Step one");
    assert_eq!(document.project.description, None);
    let edited = document
        .requirements
        .iter()
        .find(|r| r.id.to_string() == id("req", 14))
        .unwrap();
    let target_edited = s
        .target_project
        .document()
        .requirements
        .iter()
        .find(|r| r.id == edited.id)
        .unwrap();
    assert_eq!(edited.title, target_edited.title);
    assert_eq!(edited.statement, target_edited.statement);

    // Records created after the target state are removed.
    assert!(
        !document
            .requirements
            .iter()
            .any(|r| r.id == s.added_requirement)
    );
    assert!(artifact(project, s.added_artifact).is_none());
    assert_eq!(
        document.links.len(),
        s.target_project.document().links.len()
    );

    // The restore record names the target state.
    let record = document
        .provenance
        .iter()
        .find(|p| p.id == restore)
        .unwrap();
    assert_eq!(record.activity, Activity::Restore { target: s.first });
    assert_eq!(
        document.provenance.len(),
        before.document().provenance.len() + 1
    );
}

#[test]
fn changed_records_get_a_new_revision_and_keep_their_creation() {
    let mut s = scenario();
    let before = s.h.project.clone();
    let restore = restored(&mut s.h, s.first, &s.target);
    for record in [id("prj", 1), id("req", 14), id("ent", 22)] {
        let (old, new) = (
            provenance_of(&before, &record),
            provenance_of(&s.h.project, &record),
        );
        assert_eq!(new.rev, old.rev + 1, "{record}");
        assert_eq!(new.created, old.created, "{record}");
        assert_eq!(new.modified, restore, "{record}");
    }
}

#[test]
fn unchanged_records_keep_their_provenance() {
    let mut s = scenario();
    let before = s.h.project.clone();
    restored(&mut s.h, s.first, &s.target);
    for record in [
        id("req", 11),
        id("req", 13),
        id("ent", 21),
        id("ent", 23),
        id("art", 32),
        id("art", 33),
        id("lnk", 41),
        id("pln", 51),
    ] {
        assert_eq!(
            provenance_of(&s.h.project, &record),
            provenance_of(&before, &record),
            "{record}"
        );
    }
    assert_eq!(
        s.h.project.document().validations,
        before.document().validations
    );
}

#[test]
fn user_owned_artifacts_are_kept() {
    let mut s = scenario();
    let before = s.h.project.clone();
    restored(&mut s.h, s.first, &s.target);

    // Not in the target state: kept with its record and content.
    assert!(artifact(&s.target_project, s.user_artifact).is_none());
    assert_eq!(
        artifact(&s.h.project, s.user_artifact),
        artifact(&before, s.user_artifact)
    );
    // Other content in the target state: the current record is kept.
    let existing: ArtifactId = id("art", 31).parse().unwrap();
    assert_ne!(
        artifact(&s.target_project, existing),
        artifact(&before, existing)
    );
    assert_eq!(
        artifact(&s.h.project, existing),
        artifact(&before, existing)
    );
    assert_eq!(
        artifact(&s.h.project, existing)
            .unwrap()
            .content
            .as_ref()
            .unwrap()
            .digest,
        digest('e')
    );
    // With the user-owned artifacts, the result differs from the target state.
    assert_ne!(
        content(&state(&s.h.project), true),
        content(&s.target, true)
    );
}

#[test]
fn a_restore_can_be_restored_and_returning_records_continue_their_revisions() {
    let mut h = Harness::example();
    let applied = h.ok(&model(), json!([new_requirement("n"), refines("n")]));
    let created = applied.provenance;
    let after_creation = state(&h.project);
    let RecordRef::Requirement(requirement) = applied.temps[&"n".to_owned().try_into().unwrap()]
    else {
        unreachable!()
    };
    let edited = h
        .ok(
            &user(),
            json!([{"op": "edit_requirement", "requirement": {"id": requirement.to_string()},
            "kind": "constraint", "priority": "should", "title": "Edited", "statement": "Edited.",
            "origin": {"type": "user", "quote": "Edit it."}, "acceptance": []}]),
        )
        .provenance;
    let after_edit = state(&h.project);
    let last = provenance_of(&h.project, &requirement.to_string());
    assert_eq!(last.rev, 2);

    // Back to the fixture state: the requirement is removed.
    let fixture = Project::load(&read(EXAMPLE), &h.registry).unwrap();
    let first = fixture.document().provenance[0].id;
    restored(&mut h, first, &state(&fixture));
    assert!(
        !h.project
            .document()
            .requirements
            .iter()
            .any(|r| r.id == requirement)
    );

    // The history knows that the requirement reached rev 2. Returning to the
    // state after its creation (rev 1 there) continues from rev 2.
    let mut previous = PreviousRevisions::new();
    previous.record(requirement, last.rev);
    previous.record(requirement, 1);
    let restore = restore(
        &mut h,
        &Source::user_restore(created),
        &after_creation,
        &previous,
    )
    .unwrap();
    let returned = provenance_of(&h.project, &requirement.to_string());
    assert_eq!(
        returned,
        RecordProvenance {
            rev: 3,
            created: last.created,
            modified: restore
        }
    );

    // A restore is itself restorable: back to the edited state.
    let restore = restored(&mut h, edited, &after_edit);
    let edited_again = provenance_of(&h.project, &requirement.to_string());
    assert_eq!((edited_again.rev, edited_again.modified), (4, restore));
    assert_eq!(
        content(&state(&h.project), true),
        content(&after_edit, true)
    );
}

#[test]
fn a_returning_record_without_history_continues_after_its_target_revision() {
    let mut h = Harness::example();
    let applied = h.ok(&model(), json!([new_requirement("n"), refines("n")]));
    let after_creation = state(&h.project);
    let RecordRef::Requirement(requirement) = applied.temps[&"n".to_owned().try_into().unwrap()]
    else {
        unreachable!()
    };
    let fixture = Project::load(&read(EXAMPLE), &h.registry).unwrap();
    restored(
        &mut h,
        fixture.document().provenance[0].id,
        &state(&fixture),
    );
    restored(&mut h, applied.provenance, &after_creation);
    // Never below or equal to a revision it had before.
    assert_eq!(provenance_of(&h.project, &requirement.to_string()).rev, 2);
}

#[test]
fn conflicts_with_kept_user_owned_artifacts_are_rejected() {
    let mut s = scenario();
    let existing = id("art", 31);

    // The target records a current user-owned artifact as generated.
    let mut value: Value = serde_json::from_slice(&s.target).unwrap();
    for a in value["artifacts"].as_array_mut().unwrap() {
        if a["id"] == existing {
            a["ownership"] = json!("generated");
        }
    }
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(&error, RestoreError::UserArtifactConflict { artifact, .. } if artifact.to_string() == existing),
        "{error}"
    );

    // The target has a user-owned artifact that the project does not have.
    let mut value: Value = serde_json::from_slice(&s.target).unwrap();
    let mut invented = value["artifacts"][0].clone();
    invented["id"] = json!(id("art", 39));
    invented["path"] = json!("docs/invented.md");
    value["artifacts"].as_array_mut().unwrap().push(invented);
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(&error, RestoreError::UserArtifactConflict { artifact, .. } if artifact.to_string() == id("art", 39)),
        "{error}"
    );
}

#[test]
fn a_returning_artifact_on_the_path_of_a_kept_user_artifact_is_rejected() {
    let mut h = Harness::example();
    let applied = h.ok(&model(), json!([{"op": "add_artifact", "temp": "g", "kind": "example.report",
        "path": "docs/shared.md", "ownership": "generated"},
        {"op": "add_link", "kind": "core.describes", "from": {"temp": "g"}, "to": by_id("ent", 21)}]));
    let with_generated = state(&h.project);
    let fixture = Project::load(&read(EXAMPLE), &h.registry).unwrap();
    restored(
        &mut h,
        fixture.document().provenance[0].id,
        &state(&fixture),
    );
    // The user then adds a file whose path differs only in letter case.
    let user = h
        .ok(
            &user(),
            json!([{"op": "add_artifact", "temp": "u", "kind": "core.document",
            "path": "Docs/Shared.md", "ownership": "user"},
            {"op": "record_artifact_content", "artifact": {"temp": "u"}, "digest": digest('f'),
             "size_bytes": 3}]),
        )
        .temps[&"u".to_owned().try_into().unwrap()];
    let error = rejected(&mut h, applied.provenance, &with_generated);
    assert!(
        matches!(&error, RestoreError::PathConflict { kept, .. } if RecordRef::Artifact(*kept) == user),
        "{error}"
    );
}

#[test]
fn only_the_user_can_restore() {
    let mut s = scenario();
    for source in [user(), Source::user_import(), model(), tool(), system()] {
        let error = restore(&mut s.h, &source, &s.target, &PreviousRevisions::new()).unwrap_err();
        assert!(matches!(error, RestoreError::NotPermitted(_)), "{error}");
    }
    // A restore source is not accepted by the write path or for new projects.
    let error =
        s.h.apply(
            &Source::user_restore(s.first),
            json!([{"op": "set_project_info",
            "name": "Sneaky", "description": null}]),
        )
        .unwrap_err();
    assert!(
        matches!(error.kind, WriteErrorKind::NotPermitted(_)),
        "{error}"
    );
    let mut env = WriteEnv {
        registry: &s.h.registry,
        clock: &mut s.h.clock,
        ids: &mut s.h.ids,
    };
    assert!(Project::create(&Source::user_restore(s.first), text("New"), None, &mut env).is_err());
}

#[test]
fn unknown_or_invalid_targets_are_rejected() {
    let mut s = scenario();
    let target = state_value(&s.target_project);

    let unknown: ProvenanceId = id("prv", 99).parse().unwrap();
    assert!(matches!(
        rejected(&mut s.h, unknown, &s.target),
        RestoreError::UnknownTarget(p) if p == unknown
    ));

    let error = rejected(&mut s.h, s.first, b"{\"format\": ");
    assert!(
        matches!(error, RestoreError::InvalidTarget(LoadError::Json(_))),
        "{error}"
    );

    let mut value = target.clone();
    value["unexpected"] = json!(1);
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(error, RestoreError::InvalidTarget(LoadError::Schema { .. })),
        "{error}"
    );

    // A target that needs a migration is not restored.
    let mut value = target.clone();
    value["domains"][0]["version"] = json!(0);
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(&error, RestoreError::InvalidTarget(e) if e.needs_migration()),
        "{error}"
    );

    let mut value = target.clone();
    value["project"]["id"] = json!(id("prj", 2));
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(matches!(error, RestoreError::TargetMismatch(_)), "{error}");

    let with_provenance = s.h.project.to_canonical_json();
    let error = rejected(&mut s.h, s.first, with_provenance.as_bytes());
    assert!(matches!(error, RestoreError::TargetMismatch(_)), "{error}");

    // The result must pass the invariants: a dangling reference, and a
    // reference to a provenance record that does not exist. (The provenance
    // of records that exist in the project is taken from the project.)
    let mut value = target.clone();
    value["links"][0]["to"] = json!(id("req", 19));
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(&error, RestoreError::Invalid(LoadError::Invariant(e)) if e.rule == Rule::ReferenceResolves),
        "{error}"
    );
    let mut value = target.clone();
    value["validations"][0]["provenance"] = json!(id("prv", 98));
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(
        matches!(&error, RestoreError::Invalid(LoadError::Invariant(e)) if e.rule == Rule::ProvenanceResolves),
        "{error}"
    );
}

/// The project with the revision of `record` set to `rev`.
fn with_revision(project: &Project, record: &str, rev: u32) -> Project {
    let mut value: Value = serde_json::from_str(&project.to_canonical_json()).unwrap();
    let mut found = false;
    if value["project"]["id"] == record {
        value["project"]["provenance"]["rev"] = json!(rev);
        found = true;
    }
    for collection in ["requirements", "entities", "artifacts", "links", "plans"] {
        for r in value[collection].as_array_mut().unwrap() {
            if r["id"] == record {
                r["provenance"]["rev"] = json!(rev);
                found = true;
            }
        }
    }
    assert!(found, "no record `{record}`");
    common::load(&bytes(&value)).unwrap()
}

#[track_caller]
fn assert_overflow(error: RestoreError, record: &str) {
    assert!(
        matches!(&error, RestoreError::RevisionOverflow { record: r } if r == record),
        "{error}"
    );
}

#[test]
fn a_revision_that_cannot_be_increased_is_rejected() {
    for record in [id("prj", 1), id("req", 14)] {
        // One below the limit: the restore reaches the highest revision.
        let mut s = scenario();
        s.h.project = with_revision(&s.h.project, &record, u32::MAX - 1);
        restored(&mut s.h, s.first, &s.target);
        assert_eq!(provenance_of(&s.h.project, &record).rev, u32::MAX);

        // At the limit, nothing is changed.
        let mut s = scenario();
        s.h.project = with_revision(&s.h.project, &record, u32::MAX);
        let error = rejected(&mut s.h, s.first, &s.target);
        assert_overflow(error, &record);
    }

    // The highest revision can also come from the target state or the history.
    let mut s = scenario();
    let mut target = state_value(&s.target_project);
    target["project"]["provenance"]["rev"] = json!(u32::MAX);
    let error = rejected(&mut s.h, s.first, &bytes(&target));
    assert_overflow(error, &id("prj", 1));

    let mut previous = PreviousRevisions::new();
    let entity: EntityId = id("ent", 22).parse().unwrap();
    previous.record(entity, u32::MAX);
    let error = restore(
        &mut s.h,
        &Source::user_restore(s.first),
        &s.target,
        &previous,
    )
    .unwrap_err();
    assert_overflow(error, &id("ent", 22));
}

#[test]
fn a_target_equal_to_the_project_is_rejected() {
    let mut s = scenario();
    let current = state(&s.h.project);
    let error = rejected(&mut s.h, s.first, &current);
    assert!(matches!(error, RestoreError::Unchanged), "{error}");

    // Differences in user-owned artifacts alone change nothing either.
    let mut value = state_value(&s.h.project);
    for a in value["artifacts"].as_array_mut().unwrap() {
        if a["ownership"] == "user" {
            a["content"] = Value::Null;
        }
    }
    let error = rejected(&mut s.h, s.first, &bytes(&value));
    assert!(matches!(error, RestoreError::Unchanged), "{error}");
}

#[test]
fn restoring_is_deterministic() {
    let run = || {
        let mut s = scenario();
        restored(&mut s.h, s.first, &s.target);
        s.h.canonical()
    };
    let first = run();
    assert_eq!(first, run());
    // Canonical serialization round-trips byte for byte.
    let registry = common::registry();
    assert_eq!(
        Project::load(first.as_bytes(), &registry)
            .unwrap()
            .to_canonical_json(),
        first
    );
}

#[test]
fn loading_checks_restore_records() {
    let restore_record = |actor: Value, target: &str| {
        common::mutate(|value| {
            value["provenance"].as_array_mut().unwrap().push(json!({
                "id": id("prv", 90), "at": "2026-11-28T10:00:00.000Z", "actor": actor,
                "activity": {"type": "restore", "target": target}, "inputs": [], "model": null
            }));
        })
    };
    restore_record(json!({"type": "user"}), &id("prv", 1)).unwrap();
    common::assert_rule(
        restore_record(json!({"type": "system", "component": "x"}), &id("prv", 1)),
        Rule::UserDecision,
    );
    common::assert_rule(
        restore_record(json!({"type": "user"}), &id("prv", 98)),
        Rule::ProvenanceResolves,
    );
}

#[test]
fn a_preview_shows_what_a_restore_does_without_changing_the_project() {
    let mut s = scenario();
    let canonical = s.h.canonical();
    let preview =
        s.h.project
            .preview_restore(s.first, &s.target, &PreviousRevisions::new(), &s.h.registry)
            .unwrap();
    assert_eq!(s.h.canonical(), canonical, "a preview changed the project");

    let changes = &preview.changes;
    assert_eq!(changes.parts, ["project"]);
    for record in [id("req", 14), id("ent", 22)] {
        assert!(changes.changed.contains(&record), "{record}: {changes:?}");
    }
    for record in [
        s.added_requirement.to_string(),
        s.added_artifact.to_string(),
    ] {
        assert!(changes.removed.contains(&record), "{record}: {changes:?}");
    }
    assert!(changes.returning.is_empty());
    // User-owned artifacts are kept, not changed or removed.
    let user = s.user_artifact.to_string();
    let existing: ArtifactId = id("art", 31).parse().unwrap();
    assert!(!changes.changed.contains(&existing.to_string()));
    assert!(!changes.removed.contains(&user));
    assert_eq!(
        preview.kept,
        [
            KeptArtifact {
                artifact: existing,
                target: KeptTarget::Different
            },
            KeptArtifact {
                artifact: s.user_artifact,
                target: KeptTarget::Absent
            },
        ]
    );

    // The restore itself gives the same project, apart from its own
    // provenance record.
    let provenance = restored(&mut s.h, s.first, &s.target);
    let placeholder = ProvenanceId::from_uuid(uuid::Uuid::nil()).to_string();
    assert_eq!(
        preview
            .project
            .to_state_json()
            .replace(&placeholder, &provenance.to_string()),
        s.h.project.to_state_json()
    );
    // It is rejected for the same reasons.
    let error =
        s.h.project
            .preview_restore(
                s.first,
                &state(&s.h.project),
                &PreviousRevisions::new(),
                &s.h.registry,
            )
            .unwrap_err();
    assert!(matches!(error, RestoreError::Unchanged), "{error}");
}

#[test]
fn previous_revisions_are_read_from_previous_versions() {
    let requirement: RequirementId = id("req", 14).parse().unwrap();
    let link: LinkId = id("lnk", 41).parse().unwrap();
    let record = |rev: u32| json!({"provenance": {"rev": rev}});
    let previous = json!({
        "project": record(9),
        "requirements": {requirement.to_string(): record(3), id("req", 15): null},
        "links": {link.to_string(): record(7)},
        "validations": {id("val", 51): {}}
    });
    let mut read = PreviousRevisions::new();
    read.record_previous_versions(previous.to_string().as_bytes())
        .unwrap();
    // A lower revision from another entry does not replace the highest.
    read.record_previous_versions(
        json!({"requirements": {requirement.to_string(): record(2)}})
            .to_string()
            .as_bytes(),
    )
    .unwrap();
    let mut expected = PreviousRevisions::new();
    expected.record(requirement, 3);
    expected.record(link, 7);
    assert_eq!(read, expected);

    for damaged in [
        json!([]),
        json!({"requirements": []}),
        json!({"requirements": {"x": record(1)}}),
        json!({"requirements": {id("lnk", 41): record(1)}}),
        json!({"requirements": {requirement.to_string(): {}}}),
        json!({"requirements": {requirement.to_string(): record(1)}})
            .to_string()
            .replace("1}", "4294967296}")
            .parse()
            .unwrap(),
    ] {
        let error = PreviousRevisions::new()
            .record_previous_versions(damaged.to_string().as_bytes())
            .unwrap_err();
        assert!(matches!(error, StateError::Previous(_)), "{damaged}");
    }
}
