//! Integration tests against real SQLite files in temporary directories.

use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use text2create_ir::Project;
use text2create_ir::change::ChangeSet;
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::ProjectId;
use text2create_ir::model::RequirementStatus;
use text2create_ir::scalar::{Text, Timestamp};
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_ir::{PreviousRevisions, WriteEnv};
use text2create_store::{
    APPLICATION_ID, DATABASE_FILE, HistoryEntry, OpenProject, ProjectStore, RebuildError,
    SCHEMA_VERSION, StoreError,
};

// ------------------------------------------------------------------ helpers

/// A temporary directory removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "text2create-store-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestClock(u32);

impl Clock for TestClock {
    fn now(&mut self) -> Timestamp {
        self.0 += 1;
        Timestamp::try_from(format!(
            "2026-11-28T10:{:02}:{:02}.000Z",
            self.0 / 60,
            self.0 % 60
        ))
        .unwrap()
    }
}

struct TestIds(u128);

impl IdGenerator for TestIds {
    fn next_uuid(&mut self) -> uuid::Uuid {
        self.0 += 1;
        uuid::Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000 + self.0)
    }
}

struct Env {
    dir: TempDir,
    clock: TestClock,
    ids: TestIds,
}

impl Env {
    fn new() -> Self {
        Self {
            dir: TempDir::new(),
            clock: TestClock(0),
            ids: TestIds(0),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.0.join("projects")
    }

    /// A new store instance, as after an application restart.
    fn store(&self) -> ProjectStore {
        ProjectStore::new(self.root(), Arc::new(DomainRegistry::new()))
    }

    fn create(&mut self, name: &str) -> OpenProject {
        let store = self.store();
        store
            .create(
                &Source::user_edit(),
                text(name),
                None,
                &mut self.clock,
                &mut self.ids,
            )
            .unwrap()
    }

    fn apply(
        &mut self,
        project: &mut OpenProject,
        source: &Source,
        json: &str,
    ) -> Result<(), StoreError> {
        let changes = ChangeSet::from_json(json.as_bytes()).unwrap();
        project
            .apply(source, &changes, &mut self.clock, &mut self.ids)
            .map(|_| ())
    }
}

fn text<const N: usize>(value: &str) -> Text<N> {
    Text::try_from(value.to_owned()).unwrap()
}

fn database(store: &ProjectStore, id: ProjectId) -> PathBuf {
    store.directory(id).join(DATABASE_FILE)
}

/// A second, raw connection to a project database.
fn raw(path: &Path) -> Connection {
    Connection::open(path).unwrap()
}

fn stored_document(path: &Path) -> String {
    raw(path)
        .query_row("SELECT document FROM project_ir", [], |r| r.get(0))
        .unwrap()
}

const ADD_REQUIREMENT: &str = r#"{"inputs": [], "operations": [{"op": "add_requirement", "temp": "r",
    "kind": "functional", "priority": "must", "title": "Measure temperature",
    "statement": "Read the temperature every 5 seconds.",
    "origin": {"type": "user", "quote": "Measure the temperature."}, "acceptance": []},
    {"op": "decide_requirement", "requirement": {"temp": "r"}, "decision": "confirm"}]}"#;

const RENAME: &str = r#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Renamed", "description": "Updated."}]}"#;

fn model() -> Source {
    let digest = |c: char| {
        text2create_ir::scalar::Digest::try_from(format!("sha256:{}", c.to_string().repeat(64)))
            .unwrap()
    };
    Source::model_interpretation(
        text("ollama"),
        text("example-model"),
        text2create_ir::model::ModelInvocation {
            prompt_digest: digest('a'),
            response_digest: digest('b'),
        },
    )
}

// ------------------------------------------------- create, reopen, update, list

#[test]
fn create_save_close_and_reopen_after_a_restart() {
    let mut env = Env::new();
    let mut project = env.create("Fan controller");
    let id = project.id();
    env.apply(&mut project, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap();
    let saved = project.project().to_canonical_json();
    project.close().unwrap();

    // A new store instance represents a restarted application.
    let store = env.store();
    let reopened = store.open(id).unwrap();
    assert_eq!(reopened.project().to_canonical_json(), saved);
    let requirement = &reopened.project().document().requirements[0];
    assert!(matches!(
        requirement.status,
        RequirementStatus::Confirmed { .. }
    ));
    // The database file holds exactly the canonical document.
    assert_eq!(stored_document(&database(&store, id)), saved);
}

#[test]
fn updates_are_persisted_in_order() {
    let mut env = Env::new();
    let mut project = env.create("Original");
    let id = project.id();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    env.apply(&mut project, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap();
    let expected = project.project().to_canonical_json();
    drop(project);
    let reopened = env.store().open(id).unwrap();
    let document = reopened.project().document();
    assert_eq!(document.project.name.as_str(), "Renamed");
    assert_eq!(document.project.provenance.rev, 2);
    assert_eq!(document.provenance.len(), 3);
    assert_eq!(reopened.project().to_canonical_json(), expected);
}

#[test]
fn list_returns_basic_information_most_recent_first() {
    let mut env = Env::new();
    assert!(
        env.store().list().unwrap().projects.is_empty(),
        "a missing root is an empty list"
    );
    let first = env.create("First");
    let mut second = env.create("Second");
    let third = env.create("Third");
    env.apply(&mut second, &Source::user_edit(), RENAME)
        .unwrap();
    let (first, second, third) = (first.id(), second.id(), third.id());
    // Directories that do not belong to the store are ignored.
    fs::create_dir_all(env.root().join("notes")).unwrap();
    fs::create_dir_all(env.root().join(format!(".creating-{third}"))).unwrap();
    fs::write(env.root().join("file.txt"), "x").unwrap();

    let list = env.store().list().unwrap();
    let names: Vec<_> = list
        .projects
        .iter()
        .map(|p| (p.id, p.name.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![(second, "Renamed"), (third, "Third"), (first, "First")]
    );
    assert!(list.unreadable.is_empty());
    assert!(list.projects[0].updated_at > list.projects[1].updated_at);
}

#[test]
fn listing_reports_damaged_projects_without_failing() {
    let mut env = Env::new();
    let good = env.create("Good").id();
    let bad = env.create("Bad").id();
    let store = env.store();
    fs::write(database(&store, bad), b"not a database").unwrap();
    let list = store.list().unwrap();
    assert_eq!(list.projects.len(), 1);
    assert_eq!(list.projects[0].id, good);
    assert_eq!(list.unreadable.len(), 1);
    assert!(matches!(
        list.unreadable[0].error,
        StoreError::NotAProject(_)
    ));
}

// ------------------------------------------------------- missing and invalid

#[test]
fn opening_a_missing_project_fails() {
    let env = Env::new();
    let id: ProjectId = "prj_01930000-0000-7000-8000-0000000000ff".parse().unwrap();
    assert!(matches!(env.store().open(id), Err(StoreError::NotFound(missing)) if missing == id));
}

/// Opens a project after `damage` was applied to its database with a raw
/// connection, and checks that the failed open did not modify the file.
fn open_damaged(damage: &str) -> StoreError {
    let mut env = Env::new();
    let id = env.create("Damaged").id();
    let store = env.store();
    let path = database(&store, id);
    raw(&path).execute_batch(damage).unwrap();
    let before = fs::read(&path).unwrap();
    let error = store.open(id).err().expect("expected the open to fail");
    assert_eq!(
        fs::read(&path).unwrap(),
        before,
        "a failed open modified the database"
    );
    error
}

#[test]
fn invalid_stored_ir_is_rejected() {
    assert!(matches!(
        open_damaged("UPDATE project_ir SET document = '{\"format\": 1}'"),
        StoreError::InvalidIr(_)
    ));
    // A repeated key is rejected by the strict parser, not silently collapsed.
    assert!(matches!(
        open_damaged(
            "UPDATE project_ir SET document = replace(document, '\"name\": \"Damaged\",', '\"name\": \"Damaged\", \"name\": \"Other\",')"
        ),
        StoreError::InvalidIr(text2create_ir::LoadError::Json(_))
    ));
    // An invariant violation in the stored document.
    assert!(matches!(
        open_damaged(
            "UPDATE project_ir SET document = replace(document, '\"rev\": 1', '\"rev\": 0')"
        ),
        StoreError::InvalidIr(text2create_ir::LoadError::Invariant(_))
    ));
}

#[test]
fn unsupported_ir_versions_are_rejected_without_modification() {
    assert!(matches!(
        open_damaged(
            "UPDATE project_ir SET document = replace(document, '\"version\": 1', '\"version\": 2')"
        ),
        StoreError::InvalidIr(text2create_ir::LoadError::NewerFormat { found: 2, .. })
    ));
}

#[test]
fn inconsistent_or_missing_records_are_reported_as_damage() {
    assert!(matches!(
        open_damaged("UPDATE project_ir SET name = 'Something else'"),
        StoreError::Corrupt(_)
    ));
    assert!(matches!(
        open_damaged("DELETE FROM project_ir"),
        StoreError::Corrupt(_)
    ));
}

#[test]
fn newer_or_foreign_databases_are_refused_without_modification() {
    assert!(matches!(
        open_damaged("PRAGMA user_version = 99"),
        StoreError::NewerSchema {
            found: 99,
            supported: SCHEMA_VERSION
        }
    ));
    assert!(matches!(
        open_damaged("PRAGMA application_id = 1"),
        StoreError::NotAProject(_)
    ));
}

#[test]
fn other_sqlite_databases_are_refused_without_modification() {
    let mut env = Env::new();
    let id = env.create("Replaced").id();
    let store = env.store();
    let path = database(&store, id);
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", path.display()));
    }
    // A database of another application, in rollback-journal mode.
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE notes (text TEXT); INSERT INTO notes VALUES ('keep'); PRAGMA user_version = 1;")
        .unwrap();
    let before = fs::read(&path).unwrap();
    assert!(matches!(store.open(id), Err(StoreError::NotAProject(_))));
    assert_eq!(fs::read(&path).unwrap(), before);
    let mode: String = raw(&path)
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete", "the refused database was switched to WAL");
}

#[test]
fn files_that_are_not_databases_are_refused() {
    let mut env = Env::new();
    let id = env.create("Replaced").id();
    let store = env.store();
    let path = database(&store, id);
    fs::write(&path, b"plain text, not SQLite").unwrap();
    assert!(matches!(store.open(id), Err(StoreError::NotAProject(_))));
    assert_eq!(fs::read(&path).unwrap(), b"plain text, not SQLite");
}

// ------------------------------------------------------------- failed writes

#[test]
fn a_rejected_change_set_changes_neither_the_project_nor_the_database() {
    let mut env = Env::new();
    let mut project = env.create("Protected");
    env.apply(
        &mut project,
        &model(),
        r#"{"inputs": [], "operations": [{"op": "add_requirement",
        "kind": "functional", "priority": "must", "title": "T", "statement": "S.",
        "origin": {"type": "inferred", "rationale": "R."}, "acceptance": []}]}"#,
    )
    .unwrap();
    let id = project.id();
    let path = database(&env.store(), id);
    let before = (
        project.project().to_canonical_json(),
        stored_document(&path),
    );
    let requirement = project.project().document().requirements[0].id;
    // A model cannot confirm a requirement.
    let error = env.apply(&mut project, &model(), &format!(
        r#"{{"inputs": [], "operations": [{{"op": "decide_requirement", "requirement": {{"id": "{requirement}"}}, "decision": "confirm"}}]}}"#
    )).unwrap_err();
    assert!(matches!(error, StoreError::Write(_)));
    assert_eq!(
        (
            project.project().to_canonical_json(),
            stored_document(&path)
        ),
        before
    );
}

#[test]
fn a_failing_database_write_keeps_the_previous_state() {
    let mut env = Env::new();
    let mut project = env.create("Injected");
    let id = project.id();
    let path = database(&env.store(), id);
    let before = project.project().to_canonical_json();
    // Failure injection: every update of the stored record fails.
    raw(&path)
        .execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON project_ir BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")
        .unwrap();
    let error = env
        .apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    // Neither the open project nor the database changed.
    assert_eq!(project.project().to_canonical_json(), before);
    assert_eq!(stored_document(&path), before);
    // After the fault is removed, the same project can be saved again.
    raw(&path).execute_batch("DROP TRIGGER fail;").unwrap();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    drop(project);
    let reopened = env.store().open(id).unwrap();
    assert_eq!(
        reopened.project().document().project.name.as_str(),
        "Renamed"
    );
}

#[test]
fn an_interrupted_write_is_not_visible_after_reopening() {
    let mut env = Env::new();
    let project = env.create("Interrupted");
    let id = project.id();
    let before = project.project().to_canonical_json();
    project.close().unwrap();
    let path = database(&env.store(), id);
    // A writer that stops before committing, as in a crash.
    {
        let mut connection = raw(&path);
        let transaction = connection.transaction().unwrap();
        transaction
            .execute(
                "UPDATE project_ir SET document = 'garbage', revision = revision + 1",
                [],
            )
            .unwrap();
        std::mem::forget(transaction);
        // The connection is closed without a commit.
    }
    let reopened = env.store().open(id).unwrap();
    assert_eq!(reopened.project().to_canonical_json(), before);
}

#[test]
fn concurrent_writers_cannot_overwrite_each_other() {
    let mut env = Env::new();
    let mut first = env.create("Shared");
    let id = first.id();
    let mut second = env.store().open(id).unwrap();
    env.apply(&mut first, &Source::user_edit(), RENAME).unwrap();
    let stale = second.project().to_canonical_json();
    let error = env
        .apply(&mut second, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap_err();
    assert!(matches!(error, StoreError::Conflict));
    assert_eq!(second.project().to_canonical_json(), stale);
    // The first writer's change is kept.
    assert_eq!(
        stored_document(&database(&env.store(), id)),
        first.project().to_canonical_json()
    );
}

#[test]
fn a_failed_create_leaves_no_project_behind() {
    let mut env = Env::new();
    // The root path is a file, so no directory can be created in it.
    fs::write(env.root(), b"in the way").unwrap();
    let store = env.store();
    let result = store.create(
        &Source::user_edit(),
        text("X"),
        None,
        &mut env.clock,
        &mut env.ids,
    );
    assert!(matches!(result, Err(StoreError::Io(_))));
    assert_eq!(fs::read(env.root()).unwrap(), b"in the way");
}

#[test]
fn create_never_overwrites_an_existing_project() {
    let mut env = Env::new();
    let original = env.create("Original");
    let id = original.id();
    let path = database(&env.store(), id);
    let before = fs::read(&path).unwrap();
    drop(original);
    // The same identifier generator state produces the same project ID again.
    env.ids = TestIds(0);
    let store = env.store();
    let result = store.create(
        &Source::user_edit(),
        text("Copy"),
        None,
        &mut env.clock,
        &mut env.ids,
    );
    assert!(matches!(result, Err(StoreError::AlreadyExists(existing)) if existing == id));
    assert_eq!(fs::read(&path).unwrap(), before);
}

// ---------------------------------------------------------------- schema

#[test]
fn new_databases_record_the_application_and_schema_version() {
    let mut env = Env::new();
    let id = env.create("Versioned").id();
    let connection = raw(&database(&env.store(), id));
    let application_id: i32 = connection
        .query_row("PRAGMA application_id", [], |r| r.get(0))
        .unwrap();
    let version: u32 = connection
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    let mode: String = connection
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        (application_id, version, mode.as_str()),
        (APPLICATION_ID, SCHEMA_VERSION, "wal")
    );
}

// ---------------------------------------------------------------- history

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(bytes);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// The digest that a history entry records for the state of `project`.
fn state_digest(project: &Project) -> String {
    sha256(project.to_state_json().as_bytes())
}

fn history(project: &OpenProject) -> Vec<HistoryEntry> {
    project.history().unwrap()
}

fn changes(json: &str) -> ChangeSet {
    ChangeSet::from_json(json.as_bytes()).unwrap()
}

fn previous(entry: &HistoryEntry) -> Value {
    serde_json::from_str(&entry.previous).unwrap()
}

/// A part of the document of `project` as JSON.
fn part(project: &Project, pointer: &str) -> Value {
    let document: Value = serde_json::from_str(&project.to_canonical_json()).unwrap();
    document.pointer(pointer).unwrap().clone()
}

fn stored_revision(path: &Path) -> i64 {
    raw(path)
        .query_row("SELECT revision FROM project_ir", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn creating_a_project_records_the_first_history_entry() {
    let mut env = Env::new();
    let project = env.create("Recorded");
    let created = project.project().document().provenance[0].id;
    let state = state_digest(project.project());
    assert_eq!(
        history(&project),
        [HistoryEntry {
            revision: 1,
            provenance: created,
            changes: None,
            previous: "{}".to_owned(),
            state_digest: state.try_into().unwrap(),
        }]
    );
    // The state is the document without its provenance list.
    let state: Value = serde_json::from_str(&project.project().to_state_json()).unwrap();
    let mut document: Value = serde_json::from_str(&project.project().to_canonical_json()).unwrap();
    assert_ne!(document["provenance"], json!([]));
    document["provenance"] = json!([]);
    assert_eq!(state, document);
}

#[test]
fn every_saved_change_adds_one_entry_in_order() {
    let mut env = Env::new();
    let mut project = env.create("Ordered");
    let mut expected = vec![(None, state_digest(project.project()))];
    for json in [
        RENAME,
        ADD_REQUIREMENT,
        RENAME.replace("Renamed", "Again").as_str(),
    ] {
        let before = history(&project).len();
        env.apply(&mut project, &Source::user_edit(), json).unwrap();
        let entries = history(&project);
        assert_eq!(entries.len(), before + 1);
        let last = entries.last().unwrap();
        // The provenance record of the change, which the document now ends with.
        let document = project.project().document();
        assert!(document.provenance.iter().any(|p| p.id == last.provenance));
        assert_eq!(
            last.revision,
            stored_revision(&database(&env.store(), project.id()))
        );
        expected.push((Some(changes(json)), state_digest(project.project())));
    }
    let entries = history(&project);
    assert_eq!(
        entries.iter().map(|e| e.revision).collect::<Vec<_>>(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        entries
            .iter()
            .map(|e| (e.changes.clone(), e.state_digest.as_str().to_owned()))
            .collect::<Vec<_>>(),
        expected
    );
    // The operations keep their original order.
    let operations = &entries[2].changes.as_ref().unwrap().operations;
    assert_eq!(operations, &changes(ADD_REQUIREMENT).operations);
    // Every provenance record of a change has exactly one entry.
    let mut provenance: Vec<_> = entries.iter().map(|e| e.provenance).collect();
    provenance.sort();
    provenance.dedup();
    assert_eq!(provenance.len(), 4);
}

#[test]
fn entries_record_the_previous_versions_of_what_changed() {
    let mut env = Env::new();
    let mut project = env.create("Before");
    let original = project.project().clone();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    let renamed = project.project().clone();
    env.apply(&mut project, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap();
    let added = project.project().clone();
    let requirement = added.document().requirements[0].id;
    env.apply(
        &mut project,
        &Source::user_edit(),
        &format!(
            r#"{{"inputs": [], "operations": [{{"op": "edit_requirement",
            "requirement": {{"id": "{requirement}"}}, "kind": "functional", "priority": "should",
            "title": "Measure temperature", "statement": "Read the temperature every second.",
            "origin": {{"type": "user", "quote": "Faster."}}, "acceptance": []}}]}}"#
        ),
    )
    .unwrap();

    let entries = history(&project);
    // Renaming changed only the project information.
    assert_eq!(
        previous(&entries[1]),
        json!({"project": part(&original, "/project")})
    );
    // Adding a requirement: it did not exist before.
    assert_eq!(
        previous(&entries[2]),
        json!({"requirements": {requirement.to_string(): null}})
    );
    // Editing it: its version before the edit.
    assert_eq!(
        previous(&entries[3]),
        json!({"requirements": {requirement.to_string(): part(&added, "/requirements/0")}})
    );
    assert_ne!(
        part(&added, "/requirements/0"),
        part(project.project(), "/requirements/0")
    );
    assert_eq!(part(&renamed, "/project"), part(&added, "/project"));
}

#[test]
fn failed_and_conflicting_saves_add_no_entry() {
    let mut env = Env::new();
    let mut first = env.create("Contested");
    let id = first.id();
    let mut second = env.store().open(id).unwrap();

    // Rejected by the write path: an empty change set.
    let error = env
        .apply(
            &mut first,
            &Source::user_edit(),
            r#"{"inputs": [], "operations": []}"#,
        )
        .unwrap_err();
    assert!(matches!(error, StoreError::Write(_)), "{error}");
    assert_eq!(history(&first).len(), 1);

    // A conflicting save of a second connection.
    env.apply(&mut first, &Source::user_edit(), RENAME).unwrap();
    let error = env
        .apply(&mut second, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap_err();
    assert!(matches!(error, StoreError::Conflict));
    let entries = history(&second);
    assert_eq!(entries, history(&first));
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].changes, Some(changes(RENAME)));
}

#[test]
fn a_failing_history_write_rolls_back_the_document() {
    let mut env = Env::new();
    let mut project = env.create("Atomic");
    let id = project.id();
    let path = database(&env.store(), id);
    let before = (
        project.project().to_canonical_json(),
        stored_document(&path),
        stored_revision(&path),
        history(&project),
    );
    // Failure injection: the history entry cannot be written, after the
    // document was updated in the same transaction.
    raw(&path)
        .execute_batch("CREATE TRIGGER fail BEFORE INSERT ON history BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")
        .unwrap();
    let error = env
        .apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    assert_eq!(
        (
            project.project().to_canonical_json(),
            stored_document(&path),
            stored_revision(&path),
            history(&project),
        ),
        before
    );

    // After the fault is removed, the next save gets the next revision.
    raw(&path).execute_batch("DROP TRIGGER fail;").unwrap();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    let entries = history(&project);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].revision, 2);
    assert_eq!(stored_revision(&path), 2);
}

#[test]
fn a_failing_document_write_adds_no_entry() {
    let mut env = Env::new();
    let mut project = env.create("Atomic");
    let path = database(&env.store(), project.id());
    raw(&path)
        .execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON project_ir BEGIN SELECT RAISE(ABORT, 'injected failure'); END;")
        .unwrap();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap_err();
    assert_eq!(history(&project).len(), 1);
}

#[test]
fn the_history_is_kept_after_reopening() {
    let mut env = Env::new();
    let mut project = env.create("Kept");
    let id = project.id();
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    env.apply(&mut project, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap();
    let entries = history(&project);
    project.close().unwrap();

    let reopened = env.store().open(id).unwrap();
    assert_eq!(history(&reopened), entries);
    // The last entry describes the stored state.
    assert_eq!(
        entries.last().unwrap().state_digest.as_str(),
        state_digest(reopened.project())
    );
}

#[test]
fn a_damaged_history_entry_is_reported() {
    let mut env = Env::new();
    let project = env.create("Damaged");
    let path = database(&env.store(), project.id());
    raw(&path)
        .execute_batch("UPDATE history SET state_digest = 'sha256:nothex'")
        .unwrap();
    assert!(matches!(project.history(), Err(StoreError::Corrupt(_))));
}

#[test]
fn previous_versions_must_be_a_json_object() {
    let mut env = Env::new();
    let mut project = env.create("Checked");
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    let path = database(&env.store(), project.id());
    let set_previous = |value: &str| {
        raw(&path)
            .execute(
                "UPDATE history SET previous = ?1 WHERE revision = 2",
                [value],
            )
            .unwrap();
    };

    // Objects are accepted and returned as stored, also when written by hand.
    let entries = history(&project);
    assert_eq!(previous(&entries[0]), json!({}));
    assert!(previous(&entries[1]).is_object());
    for valid in ["{}", " {\"requirements\": {\"x\": null}} "] {
        set_previous(valid);
        assert_eq!(history(&project)[1].previous, valid);
    }

    // Invalid JSON, JSON5, trailing text, and other JSON values are rejected,
    // naming the revision of the entry.
    for invalid in [
        "",
        "{",
        "{a: 1}",
        "{\"a\": 1} x",
        "[]",
        "null",
        "\"text\"",
        "1",
        "true",
    ] {
        set_previous(invalid);
        match project.history() {
            Err(StoreError::Corrupt(message)) => {
                assert!(
                    message.contains("history entry 2"),
                    "{invalid:?}: {message}"
                );
            }
            other => panic!("{invalid:?} was accepted: {other:?}"),
        }
    }
}

// ------------------------------------------------------- rebuilding states

/// Everything stored in the project database, read with a separate connection.
fn database_contents(path: &Path) -> Vec<String> {
    let connection = raw(path);
    let mut rows = Vec::new();
    for sql in [
        "SELECT revision || ' ' || document FROM project_ir",
        "SELECT revision || ' ' || provenance || ' ' || ifnull(changes, '') || ' ' || previous || ' ' || state_digest FROM history ORDER BY revision",
        "SELECT digest FROM content ORDER BY digest",
    ] {
        let mut statement = connection.prepare(sql).unwrap();
        let found: Vec<String> = statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.extend(found);
    }
    rows
}

/// Expects rebuilding `revision` to fail, without changing the open project
/// or the database.
#[track_caller]
fn not_rebuilt(project: &OpenProject, path: &Path, revision: i64) -> StoreError {
    let before = (
        project.project().to_canonical_json(),
        database_contents(path),
    );
    let error = project
        .rebuild_state(revision)
        .expect_err("expected the rebuild to fail");
    assert_eq!(
        (
            project.project().to_canonical_json(),
            database_contents(path)
        ),
        before,
        "a failed rebuild changed something"
    );
    error
}

/// A project with five history entries, and its state after each of them.
struct Rebuildable {
    env: Env,
    project: OpenProject,
    path: PathBuf,
    /// `states[r - 1]` is the state after revision `r`.
    states: Vec<String>,
}

fn rebuildable() -> Rebuildable {
    let mut env = Env::new();
    let mut project = env.create("Rebuilt");
    let path = database(&env.store(), project.id());
    let mut states = vec![project.project().to_state_json()];
    // 2: the project information; 3: a new requirement; 4: an edit of it;
    // 5: several record types in one change.
    env.apply(&mut project, &Source::user_edit(), RENAME)
        .unwrap();
    states.push(project.project().to_state_json());
    env.apply(&mut project, &Source::user_edit(), ADD_REQUIREMENT)
        .unwrap();
    states.push(project.project().to_state_json());
    let requirement = project.project().document().requirements[0].id;
    env.apply(
        &mut project,
        &Source::user_edit(),
        &format!(
            r#"{{"inputs": [], "operations": [{{"op": "edit_requirement",
            "requirement": {{"id": "{requirement}"}}, "kind": "functional", "priority": "should",
            "title": "Measure temperature", "statement": "Read the temperature every second.",
            "origin": {{"type": "user", "quote": "Faster."}}, "acceptance": []}}]}}"#
        ),
    )
    .unwrap();
    states.push(project.project().to_state_json());
    env.apply(
        &mut project,
        &Source::user_edit(),
        &format!(
            r#"{{"inputs": [], "operations": [
            {{"op": "set_project_info", "name": "Final", "description": null}},
            {{"op": "add_requirement", "temp": "n", "kind": "functional", "priority": "must",
              "title": "Log readings", "statement": "Log every reading.",
              "origin": {{"type": "user", "quote": "Log it."}}, "acceptance": []}},
            {{"op": "add_link", "kind": "core.refines", "from": {{"temp": "n"}},
              "to": {{"id": "{requirement}"}}}},
            {{"op": "add_artifact", "kind": "core.document", "path": "docs/log.md",
              "ownership": "generated"}}]}}"#
        ),
    )
    .unwrap();
    states.push(project.project().to_state_json());
    Rebuildable {
        env,
        project,
        path,
        states,
    }
}

#[test]
fn every_earlier_state_is_rebuilt_and_verified() {
    let r = rebuildable();
    let entries = history(&r.project);
    assert_eq!(entries.len(), 5);
    // The last change touched the project information, requirements,
    // links, and artifacts.
    let last = previous(&entries[4]);
    for part in ["project", "requirements", "links", "artifacts"] {
        assert!(last.get(part).is_some(), "{part}");
    }
    for (revision, expected) in (1..).zip(&r.states) {
        let rebuilt = r.project.rebuild_state(revision).unwrap();
        assert_eq!(rebuilt.revision, revision);
        assert_eq!(
            rebuilt.provenance,
            entries[revision as usize - 1].provenance
        );
        assert_eq!(&rebuilt.state, expected, "revision {revision}");
        assert_eq!(rebuilt.state_digest.as_str(), sha256(expected.as_bytes()));
    }
    // The first state, after several changes: the project as created.
    let first: Value = serde_json::from_str(&r.project.rebuild_state(1).unwrap().state).unwrap();
    assert_eq!(first["project"]["name"], "Rebuilt");
    assert_eq!(first["requirements"], json!([]));
    assert_eq!(first["provenance"], json!([]));
}

#[test]
fn a_record_removed_later_is_rebuilt() {
    let mut r = rebuildable();
    let entries = history(&r.project);
    // A save that removes records, as a rollback will: back to the state
    // after revision 2, saved with its own history entry.
    let before = r.project.project().clone();
    let mut restored = before.clone();
    let registry = DomainRegistry::new();
    let mut env = WriteEnv {
        registry: &registry,
        clock: &mut r.env.clock,
        ids: &mut r.env.ids,
    };
    let provenance = restored
        .restore(
            &Source::user_restore(entries[1].provenance),
            r.states[1].as_bytes(),
            &PreviousRevisions::new(),
            &mut env,
        )
        .unwrap();
    assert!(restored.document().requirements.is_empty());
    let id = r.project.id();
    r.project.close().unwrap();
    let connection = raw(&r.path);
    connection
        .execute(
            "UPDATE project_ir SET document = ?1, name = 'Renamed', revision = 6",
            [restored.to_canonical_json()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO history (revision, provenance, changes, previous, state_digest)
             VALUES (6, ?1, NULL, ?2, ?3)",
            [
                provenance.to_string(),
                restored.previous_versions(&before),
                sha256(restored.to_state_json().as_bytes()),
            ],
        )
        .unwrap();
    let project = r.env.store().open(id).unwrap();

    // The removed requirements, link, and artifact return in the states
    // before the removal.
    for (revision, expected) in (1..).zip(&r.states) {
        assert_eq!(&project.rebuild_state(revision).unwrap().state, expected);
    }
    assert_eq!(
        project.rebuild_state(6).unwrap().state,
        project.project().to_state_json()
    );
}

#[test]
fn every_intermediate_and_target_digest_is_checked() {
    let r = rebuildable();
    let tamper = |revision: i64| {
        raw(&r.path)
            .execute(
                "UPDATE history SET state_digest = ?1 WHERE revision = ?2",
                rusqlite::params![sha256(b"another state"), revision],
            )
            .unwrap();
    };
    // An intermediate entry: every rebuild that passes it fails there.
    tamper(3);
    for target in [1, 2, 3] {
        let error = not_rebuilt(&r.project, &r.path, target);
        assert!(
            matches!(error, StoreError::Rebuild(RebuildError::DigestMismatch(3))),
            "{error}"
        );
    }
    r.project.rebuild_state(4).unwrap();
    // The target entry.
    tamper(1);
    let error = not_rebuilt(&r.project, &r.path, 1);
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::DigestMismatch(3))),
        "the newest mismatch is found first: {error}"
    );
    raw(&r.path)
        .execute(
            "UPDATE history SET state_digest = ?1 WHERE revision = 3",
            [sha256(r.states[2].as_bytes())],
        )
        .unwrap();
    let error = not_rebuilt(&r.project, &r.path, 1);
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::DigestMismatch(1))),
        "{error}"
    );
    r.project.rebuild_state(2).unwrap();
}

#[test]
fn the_current_state_must_match_the_last_entry() {
    let r = rebuildable();
    raw(&r.path)
        .execute(
            "UPDATE history SET state_digest = ?1 WHERE revision = 5",
            [sha256(b"another state")],
        )
        .unwrap();
    for target in [1, 5] {
        let error = not_rebuilt(&r.project, &r.path, target);
        assert!(
            matches!(error, StoreError::Rebuild(RebuildError::CurrentMismatch(5))),
            "{error}"
        );
    }
}

#[test]
fn missing_or_unknown_entries_are_reported() {
    let r = rebuildable();
    let error = not_rebuilt(&r.project, &r.path, 9);
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::UnknownRevision(9))),
        "{error}"
    );
    raw(&r.path)
        .execute("DELETE FROM history WHERE revision = 3", [])
        .unwrap();
    for target in [1, 2] {
        let error = not_rebuilt(&r.project, &r.path, target);
        assert!(
            matches!(error, StoreError::Rebuild(RebuildError::MissingEntry(3))),
            "{error}"
        );
    }
    let error = not_rebuilt(&r.project, &r.path, 3);
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::UnknownRevision(3))),
        "{error}"
    );
    // Entries after the gap are complete.
    assert_eq!(r.project.rebuild_state(4).unwrap().state, r.states[3]);
    // The entry of the current state is missing.
    raw(&r.path)
        .execute("DELETE FROM history WHERE revision = 5", [])
        .unwrap();
    let error = not_rebuilt(&r.project, &r.path, 4);
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::MissingEntry(5))),
        "{error}"
    );
}

#[test]
fn damaged_previous_versions_are_reported() {
    let r = rebuildable();
    let set_previous = |value: &str| {
        raw(&r.path)
            .execute(
                "UPDATE history SET previous = ?1 WHERE revision = 4",
                [value],
            )
            .unwrap();
    };
    set_previous("[]");
    let error = not_rebuilt(&r.project, &r.path, 3);
    assert!(matches!(error, StoreError::Corrupt(_)), "{error}");
    for damaged in [
        r#"{"provenance": []}"#,
        r#"{"requirements": []}"#,
        r#"{"requirements": {"req_01930000-0000-7000-8000-0000000000ff": null}}"#,
        r#"{"requirements": {"x": {"id": "y"}}}"#,
        r#"{"project": {"name": "No identifier"}}"#,
    ] {
        set_previous(damaged);
        let error = not_rebuilt(&r.project, &r.path, 3);
        assert!(
            matches!(
                error,
                StoreError::Rebuild(RebuildError::InvalidEntry { revision: 4, .. })
            ),
            "{damaged}: {error}"
        );
        // Later entries are not needed to rebuild revision 4.
        r.project.rebuild_state(4).unwrap();
    }
}

#[test]
fn a_rebuilt_state_must_pass_the_loading_checks() {
    let r = rebuildable();
    let entries = history(&r.project);
    // Entry 5 is damaged so that undoing it gives a link to a requirement
    // that does not exist, and entry 4 records the digest of that state.
    let mut damaged = previous(&entries[4]);
    let links = damaged["links"].as_object_mut().unwrap();
    let id = links.keys().next().unwrap().clone();
    let mut link = part(r.project.project(), "/links/0");
    link["to"] = json!("req_01930000-0000-7000-8000-0000000000ff");
    links.insert(id, link);
    let invalid = Project::state_before(
        r.project.project().to_state_json().as_bytes(),
        damaged.to_string().as_bytes(),
        &DomainRegistry::new(),
    )
    .unwrap();
    let connection = raw(&r.path);
    connection
        .execute(
            "UPDATE history SET previous = ?1 WHERE revision = 5",
            [damaged.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE history SET state_digest = ?1 WHERE revision = 4",
            [sha256(invalid.as_bytes())],
        )
        .unwrap();
    let error = not_rebuilt(&r.project, &r.path, 4);
    assert!(
        matches!(
            error,
            StoreError::Rebuild(RebuildError::Invalid { revision: 4, .. })
        ),
        "{error}"
    );
}

#[test]
fn a_project_saved_by_another_connection_is_not_rebuilt() {
    let mut r = rebuildable();
    let mut other = r.env.store().open(r.project.id()).unwrap();
    r.env
        .apply(&mut other, &Source::user_edit(), RENAME)
        .unwrap();
    let error = not_rebuilt(&r.project, &r.path, 1);
    assert!(matches!(error, StoreError::Conflict), "{error}");
    // The connection that saved can rebuild.
    assert_eq!(other.rebuild_state(1).unwrap().state, r.states[0]);
}
