//! Artifact files in temporary project directories (#13).

use rusqlite::Connection;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use text2create_ir::change::{ChangeSet, Operation, Ref};
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::{ArtifactId, ProjectId, ProvenanceId};
use text2create_ir::model::{Activity, Actor};
use text2create_ir::scalar::{Digest, ProjectPath, Text, Timestamp};
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_ir::{KeptArtifact, KeptTarget, PreviousRevisions, WriteEnv};
use text2create_store::{
    ArtifactError, ArtifactStatus, ArtifactWrite, DATABASE_FILE, FILES_DIRECTORY, FileAction,
    FoundFile, IrreversibleActions, MAX_RETAINED_CONTENT, OpenProject, ProjectStore, RebuildError,
    RollbackBlocker, RollbackPlan, STAGING_DIRECTORY, StoreError, WriteMode,
};

// ------------------------------------------------------------------ helpers

/// A temporary directory removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "text2create-artifact-test-{}-{}",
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
        // Restore permissions changed by a test so that removal succeeds.
        let _ = std::process::Command::new("chmod")
            .args(["-R", "u+rwx"])
            .arg(&self.0)
            .status();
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
    project: Option<OpenProject>,
}

impl Env {
    /// A new project, open.
    fn new() -> Self {
        let mut env = Self {
            dir: TempDir::new(),
            clock: TestClock(0),
            ids: TestIds(0),
            project: None,
        };
        let project = env
            .store()
            .create(
                &Source::user_edit(),
                Text::try_from("Artifacts".to_owned()).unwrap(),
                None,
                &mut env.clock,
                &mut env.ids,
            )
            .unwrap();
        env.project = Some(project);
        env
    }

    fn store(&self) -> ProjectStore {
        ProjectStore::new(self.dir.0.join("projects"), Arc::new(DomainRegistry::new()))
    }

    fn project(&mut self) -> &mut OpenProject {
        self.project.as_mut().unwrap()
    }

    fn id(&mut self) -> ProjectId {
        self.project().id()
    }

    fn directory(&mut self) -> PathBuf {
        self.project().directory().to_owned()
    }

    fn files(&mut self) -> PathBuf {
        self.directory().join(FILES_DIRECTORY)
    }

    /// Closes the project and opens it again with a new store, as after a
    /// restart.
    fn reopen(&mut self) {
        let id = self.id();
        self.project.take().unwrap().close().unwrap();
        self.project = Some(self.store().open(id).unwrap());
    }

    /// Adds an artifact reference without content.
    fn add(&mut self, path: &str, ownership: &str) -> ArtifactId {
        let json = format!(
            r#"{{"inputs": [], "operations": [{{"op": "add_artifact", "kind": "core.document",
            "path": "{path}", "ownership": "{ownership}"}}]}}"#
        );
        let changes = ChangeSet::from_json(json.as_bytes()).unwrap();
        let (clock, ids) = (&mut self.clock, &mut self.ids);
        let project = self.project.as_mut().unwrap();
        project
            .apply(&Source::user_edit(), &changes, clock, ids)
            .unwrap();
        project.project().document().artifacts.last().unwrap().id
    }

    fn write(
        &mut self,
        source: &Source,
        artifact: ArtifactId,
        bytes: &[u8],
        mode: WriteMode,
    ) -> Result<(), StoreError> {
        let (clock, ids) = (&mut self.clock, &mut self.ids);
        self.project
            .as_mut()
            .unwrap()
            .write_artifact(
                source,
                ArtifactWrite {
                    artifact,
                    bytes,
                    mode,
                    inputs: Vec::new(),
                },
                clock,
                ids,
            )
            .map(|_| ())
    }

    fn create(&mut self, artifact: ArtifactId, bytes: &[u8]) -> Result<(), StoreError> {
        self.write(&Source::user_edit(), artifact, bytes, WriteMode::Create)
    }

    fn recorded(&mut self, artifact: ArtifactId) -> Option<Digest> {
        let document = self.project().project().document();
        let artifact = document
            .artifacts
            .iter()
            .find(|a| a.id == artifact)
            .unwrap();
        artifact.content.as_ref().map(|c| c.digest.clone())
    }

    fn status(&mut self, artifact: ArtifactId) -> ArtifactStatus {
        self.project()
            .check_artifacts()
            .into_iter()
            .find(|c| c.artifact == artifact)
            .unwrap()
            .status
    }

    /// The stored document and revision, read with a separate connection.
    fn stored(&mut self) -> (String, i64) {
        let path = self.directory().join(DATABASE_FILE);
        Connection::open(path)
            .unwrap()
            .query_row("SELECT document, revision FROM project_ir", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
    }

    /// The number of retained contents, read with a separate connection.
    fn retained_count(&mut self) -> i64 {
        self.raw()
            .query_row("SELECT count(*) FROM content", [], |r| r.get(0))
            .unwrap()
    }

    fn history_len(&mut self) -> usize {
        self.project().history().unwrap().len()
    }

    fn retained(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        self.project().retained_content(&digest(bytes)).unwrap()
    }

    fn raw(&mut self) -> Connection {
        Connection::open(self.directory().join(DATABASE_FILE)).unwrap()
    }

    /// The names in `.staging/`.
    fn staged(&mut self) -> Vec<String> {
        match fs::read_dir(self.directory().join(STAGING_DIRECTORY)) {
            Ok(entries) => entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect(),
            Err(_) => Vec::new(),
        }
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let hash = sha2::Sha256::digest(bytes);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn digest(bytes: &[u8]) -> Digest {
    Digest::try_from(sha256(bytes)).unwrap()
}

/// A source that is not the user.
fn generator() -> Source {
    Source::system_import(Text::try_from("generator".to_owned()).unwrap())
}

#[track_caller]
fn assert_artifact_error(result: Result<(), StoreError>, check: impl Fn(&ArtifactError) -> bool) {
    match result {
        Err(StoreError::Artifact(error)) => assert!(check(&error), "unexpected error: {error}"),
        other => panic!("expected an artifact error, got {other:?}"),
    }
}

// -------------------------------------------------------------------- tests

#[test]
fn an_artifact_is_written_recorded_and_read_after_reopening() {
    let mut env = Env::new();
    let artifact = env.add("docs/firmware/wiring.md", "generated");
    let content = b"# Wiring\n\nGPIO 4: sensor data.\n";
    let before = env.stored().1;
    env.write(&generator(), artifact, content, WriteMode::Create)
        .unwrap();

    // The file is in the nested directories under files/.
    let path = env.files().join("docs/firmware/wiring.md");
    assert_eq!(fs::read(&path).unwrap(), content);
    assert!(env.staged().is_empty(), "{:?}", env.staged());

    // The record has the real digest and size and names the producer.
    let document = env.project().project().document().clone();
    let record = document.artifacts[0].content.as_ref().unwrap();
    assert_eq!(record.digest.as_str(), sha256(content));
    assert_eq!(record.size_bytes, content.len() as u64);
    assert_eq!(document.artifacts[0].provenance.rev, 2);
    assert_eq!(document.artifacts[0].provenance.modified, record.provenance);
    let provenance = document
        .provenance
        .iter()
        .find(|p| p.id == record.provenance)
        .unwrap();
    assert!(matches!(provenance.actor, Actor::System { .. }));
    assert_eq!(provenance.activity, Activity::Import {});
    assert_eq!(env.stored().1, before + 1);

    env.reopen();
    assert_eq!(env.project().project().document(), &document);
    let file = env.project().read_artifact(artifact).unwrap();
    assert_eq!(
        (
            file.bytes.as_slice(),
            file.digest.as_str(),
            file.matches_record
        ),
        (&content[..], sha256(content).as_str(), true)
    );
    assert!(matches!(env.status(artifact), ArtifactStatus::Unchanged));
}

#[test]
fn a_generated_file_is_replaced_only_with_its_recorded_content_expected() {
    let mut env = Env::new();
    let artifact = env.add("main.c", "generated");
    env.create(artifact, b"int main(void) { return 0; }\n")
        .unwrap();
    let path = env.files().join("main.c");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();

    // Create never overwrites.
    assert_artifact_error(
        env.create(artifact, b"other"),
        |e| matches!(e, ArtifactError::AlreadyExists { path } if path == "files/main.c"),
    );
    // A replacement must name the recorded content.
    let stale = WriteMode::Replace {
        expected: digest(b"something else"),
    };
    assert_artifact_error(env.write(&generator(), artifact, b"x", stale), |e| {
        matches!(e, ArtifactError::RecordMismatch { .. })
    });

    let expected = env.recorded(artifact).unwrap();
    env.write(
        &generator(),
        artifact,
        b"v2\n",
        WriteMode::Replace { expected },
    )
    .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"v2\n");
    assert_eq!(env.recorded(artifact).unwrap(), digest(b"v2\n"));
    // The permissions of the replaced file are kept.
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o750
    );
    assert!(env.staged().is_empty(), "{:?}", env.staged());
}

#[test]
fn user_owned_files_are_replaced_only_by_the_user() {
    let mut env = Env::new();
    let artifact = env.add("notes.txt", "user");
    env.create(artifact, b"my notes").unwrap();
    let expected = env.recorded(artifact).unwrap();
    let before = env.stored();

    let replace = WriteMode::Replace {
        expected: expected.clone(),
    };
    assert_artifact_error(
        env.write(&generator(), artifact, b"generated", replace.clone()),
        |e| matches!(e, ArtifactError::UserOwned(id) if *id == artifact),
    );
    assert_eq!(
        fs::read(env.files().join("notes.txt")).unwrap(),
        b"my notes"
    );
    assert_eq!(env.stored(), before);

    env.write(&Source::user_edit(), artifact, b"edited", replace)
        .unwrap();
    assert_eq!(fs::read(env.files().join("notes.txt")).unwrap(), b"edited");
}

#[test]
fn an_existing_file_that_was_never_recorded_is_not_overwritten() {
    let mut env = Env::new();
    let artifact = env.add("report.md", "generated");
    fs::create_dir_all(env.files()).unwrap();
    fs::write(env.files().join("report.md"), b"written by hand").unwrap();
    assert!(matches!(
        env.status(artifact),
        ArtifactStatus::Unrecorded { size_bytes: 15, .. }
    ));
    let before = env.stored();
    assert_artifact_error(env.create(artifact, b"generated"), |e| {
        matches!(e, ArtifactError::AlreadyExists { .. })
    });
    assert_eq!(
        fs::read(env.files().join("report.md")).unwrap(),
        b"written by hand"
    );
    assert_eq!(env.stored(), before);
    assert!(env.staged().is_empty());

    // Writing exactly the existing content records it without rewriting.
    let inode = |path: &Path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap());
    let path = env.files().join("report.md");
    let old = inode(&path);
    env.create(artifact, b"written by hand").unwrap();
    assert_eq!(inode(&path), old);
    assert!(matches!(env.status(artifact), ArtifactStatus::Unchanged));
}

#[test]
fn traversal_and_absolute_paths_are_rejected_by_the_write_path() {
    let mut env = Env::new();
    let before = env.stored();
    for path in [
        "../outside.txt",
        "docs/../../outside.txt",
        "/etc/passwd",
        "./a",
        "a//b",
        "a\\b",
    ] {
        let json = format!(
            r#"{{"inputs": [], "operations": [{{"op": "add_artifact", "kind": "core.document",
            "path": {}, "ownership": "generated"}}]}}"#,
            serde_json::to_string(path).unwrap()
        );
        assert!(
            ChangeSet::from_json(json.as_bytes()).is_err(),
            "{path} was accepted"
        );
    }
    assert_eq!(env.stored(), before);
    assert!(!env.dir.0.join("outside.txt").exists());
}

#[test]
fn symbolic_links_are_never_followed() {
    let mut env = Env::new();
    let outside = env.dir.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.txt"), b"secret").unwrap();
    let files = env.files();
    fs::create_dir_all(files.join("real")).unwrap();

    // A link as a parent directory, pointing outside and inside the project.
    symlink(&outside, files.join("escape")).unwrap();
    symlink(files.join("real"), files.join("inside")).unwrap();
    // A link as the file itself.
    symlink(outside.join("secret.txt"), files.join("secret.txt")).unwrap();

    let cases = [
        ("escape/new.txt", "files/escape"),
        ("escape/secret.txt", "files/escape"),
        ("inside/new.txt", "files/inside"),
        ("secret.txt", "files/secret.txt"),
    ];
    for (path, link) in cases {
        let artifact = env.add(path, "generated");
        let before = env.stored();
        assert_artifact_error(
            env.create(artifact, b"payload"),
            |e| matches!(e, ArtifactError::SymbolicLink { at, .. } if at == link),
        );
        assert_eq!(env.stored(), before, "{path}");
        match env.project().read_artifact(artifact) {
            Err(StoreError::Artifact(ArtifactError::SymbolicLink { at, .. })) => {
                assert_eq!(at, link)
            }
            other => panic!("{path}: {other:?}"),
        }
        assert!(
            matches!(
                env.status(artifact),
                ArtifactStatus::Unreadable(ArtifactError::SymbolicLink { .. })
            ),
            "{path}"
        );
    }
    // Nothing was written outside or through a link.
    let mut names: Vec<_> = fs::read_dir(&outside)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["secret.txt"]);
    assert_eq!(fs::read(outside.join("secret.txt")).unwrap(), b"secret");
    assert!(!files.join("real/new.txt").exists());
    assert!(env.staged().is_empty());
}

#[test]
fn a_linked_files_directory_is_refused() {
    let mut env = Env::new();
    let outside = env.dir.0.join("outside");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, env.files()).unwrap();
    let artifact = env.add("a.txt", "generated");
    assert_artifact_error(
        env.create(artifact, b"payload"),
        |e| matches!(e, ArtifactError::SymbolicLink { at, .. } if at == "files"),
    );
    assert!(!outside.join("a.txt").exists());
}

#[test]
fn a_file_where_a_directory_is_needed_is_reported() {
    let mut env = Env::new();
    let file = env.add("docs", "generated");
    env.create(file, b"a file").unwrap();
    let nested = env.add("docs/inner.md", "generated");
    assert_artifact_error(
        env.create(nested, b"payload"),
        |e| matches!(e, ArtifactError::NotADirectory { at, .. } if at == "files/docs"),
    );
}

#[test]
fn paths_that_differ_only_in_case_are_refused() {
    let mut env = Env::new();
    let first = env.add("Readme.md", "generated");
    let second = env.add("README.md", "generated");
    // On a case-insensitive file system both name one file, so neither is
    // written.
    assert_artifact_error(
        env.create(first, b"first"),
        |e| matches!(e, ArtifactError::PathConflict { other, .. } if *other == second),
    );
    assert_artifact_error(
        env.create(second, b"second"),
        |e| matches!(e, ArtifactError::PathConflict { other, .. } if *other == first),
    );
    assert!(!env.files().join("Readme.md").exists());
    assert!(!env.files().join("README.md").exists());
}

#[test]
fn a_failed_write_leaves_no_partial_file_and_no_record() {
    let mut env = Env::new();
    let artifact = env.add("locked/out.bin", "generated");
    let locked = env.files().join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let before = env.stored();

    assert_artifact_error(env.create(artifact, &[7; 100_000]), |e| {
        matches!(e, ArtifactError::PermissionDenied { .. })
    });
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!locked.join("out.bin").exists());
    assert!(env.staged().is_empty(), "{:?}", env.staged());
    assert_eq!(env.stored(), before);
    assert_eq!(env.recorded(artifact), None);
    assert_eq!(env.retained_count(), 0);

    // After the cause is removed, the write succeeds.
    env.create(artifact, &[7; 100_000]).unwrap();
    assert_eq!(fs::read(locked.join("out.bin")).unwrap().len(), 100_000);
}

#[test]
fn a_failed_save_restores_the_file() {
    let mut env = Env::new();
    let created = env.add("new.txt", "generated");
    let replaced = env.add("old.txt", "generated");
    env.create(replaced, b"version 1").unwrap();
    let before = env.stored();
    let path = env.directory().join(DATABASE_FILE);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE UPDATE ON project_ir BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

    // A new file is removed again.
    assert!(matches!(
        env.create(created, b"new"),
        Err(StoreError::Sqlite(_))
    ));
    assert!(!env.files().join("new.txt").exists());

    // A replaced file gets its previous content back.
    let expected = env.recorded(replaced).unwrap();
    assert!(matches!(
        env.write(
            &generator(),
            replaced,
            b"version 2",
            WriteMode::Replace { expected }
        ),
        Err(StoreError::Sqlite(_))
    ));
    assert_eq!(fs::read(env.files().join("old.txt")).unwrap(), b"version 1");

    // Neither the database nor the open project changed.
    assert_eq!(env.stored(), before);
    assert!(env.staged().is_empty(), "{:?}", env.staged());
    assert_eq!(env.recorded(created), None);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TRIGGER fail;")
        .unwrap();
    env.reopen();
    assert!(matches!(env.status(created), ArtifactStatus::NotProduced));
    assert!(matches!(env.status(replaced), ArtifactStatus::Unchanged));
}

#[test]
fn a_written_artifact_adds_one_history_entry() {
    let mut env = Env::new();
    let artifact = env.add("notes.txt", "generated");
    let before = env.project().history().unwrap();
    let record = env
        .project()
        .project()
        .document()
        .artifacts
        .iter()
        .find(|a| a.id == artifact)
        .cloned()
        .unwrap();
    env.create(artifact, b"content").unwrap();

    let entries = env.project().history().unwrap();
    assert_eq!(entries.len(), before.len() + 1);
    let entry = entries.last().unwrap();
    let changes = entry.changes.as_ref().unwrap();
    assert!(
        matches!(
            &changes.operations[..],
            [Operation::RecordArtifactContent { artifact: Ref::Id(a), digest: d, size_bytes: 7 }]
                if *a == artifact && *d == digest(b"content")
        ),
        "{changes:?}"
    );
    // The previous version of the artifact record has no content.
    let previous: serde_json::Value = serde_json::from_str(&entry.previous).unwrap();
    assert_eq!(
        previous["artifacts"][artifact.to_string()],
        serde_json::to_value(&record).unwrap()
    );
    assert_eq!(
        previous["artifacts"][artifact.to_string()]["content"],
        serde_json::Value::Null
    );
}

#[test]
fn external_changes_are_reported_and_never_overwritten() {
    let mut env = Env::new();
    let changed = env.add("changed.txt", "generated");
    let missing = env.add("missing.txt", "generated");
    let unchanged = env.add("unchanged.txt", "generated");
    let pending = env.add("pending.txt", "generated");
    for artifact in [changed, missing, unchanged] {
        env.create(artifact, b"original").unwrap();
    }
    fs::write(env.files().join("changed.txt"), b"edited outside").unwrap();
    fs::remove_file(env.files().join("missing.txt")).unwrap();
    env.reopen();
    let before = env.stored();

    match env.status(changed) {
        ArtifactStatus::Changed { digest, size_bytes } => {
            assert_eq!(
                (digest.as_str(), size_bytes),
                (sha256(b"edited outside").as_str(), 14)
            )
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(env.status(missing), ArtifactStatus::Missing));
    assert!(matches!(env.status(unchanged), ArtifactStatus::Unchanged));
    assert!(matches!(env.status(pending), ArtifactStatus::NotProduced));
    let file = env.project().read_artifact(changed).unwrap();
    assert_eq!(
        (file.bytes.as_slice(), file.matches_record),
        (&b"edited outside"[..], false)
    );
    // Checking and reading record nothing.
    assert_eq!(env.stored(), before);
    assert_eq!(env.recorded(changed).unwrap(), digest(b"original"));

    // A replacement does not overwrite the external change.
    let expected = env.recorded(changed).unwrap();
    assert_artifact_error(
        env.write(
            &generator(),
            changed,
            b"regenerated",
            WriteMode::Replace { expected },
        ),
        |e| {
            matches!(e, ArtifactError::ExternallyModified { path, found, .. }
                if path == "files/changed.txt" && *found == digest(b"edited outside"))
        },
    );
    assert_eq!(
        fs::read(env.files().join("changed.txt")).unwrap(),
        b"edited outside"
    );
    // A missing file is not silently recreated by a replacement.
    let expected = env.recorded(missing).unwrap();
    assert_artifact_error(
        env.write(&generator(), missing, b"x", WriteMode::Replace { expected }),
        |e| matches!(e, ArtifactError::Missing { .. }),
    );
    assert_eq!(env.stored(), before);
    assert!(env.staged().is_empty());
}

#[test]
fn unknown_artifacts_are_reported() {
    let mut env = Env::new();
    let unknown = ArtifactId::from_uuid(uuid::Uuid::from_u128(1));
    assert_artifact_error(
        env.create(unknown, b"x"),
        |e| matches!(e, ArtifactError::UnknownArtifact(id) if *id == unknown),
    );
    assert!(!env.files().exists());
}

// --------------------------------------------------------- retained content

#[test]
fn each_written_content_is_retained_once() {
    let mut env = Env::new();
    let first = env.add("a.txt", "generated");
    let second = env.add("b.txt", "generated");
    env.create(first, b"same").unwrap();
    env.create(second, b"same").unwrap();
    assert_eq!(env.retained_count(), 1);
    assert_eq!(env.retained(b"same").as_deref(), Some(&b"same"[..]));

    // Different content is stored separately, and a replaced content stays
    // retained for a later rollback.
    let expected = env.recorded(first).unwrap();
    env.write(
        &generator(),
        first,
        b"other",
        WriteMode::Replace { expected },
    )
    .unwrap();
    assert_eq!(env.retained_count(), 2);
    assert_eq!(env.retained(b"same").as_deref(), Some(&b"same"[..]));
    assert_eq!(env.retained(b"other").as_deref(), Some(&b"other"[..]));

    // Writing content a file already has records and retains it once.
    let third = env.add("c.txt", "generated");
    fs::write(env.files().join("c.txt"), b"other").unwrap();
    env.create(third, b"other").unwrap();
    assert_eq!(env.retained_count(), 2);

    // Retained content survives reopening.
    env.reopen();
    assert_eq!(env.retained(b"other").as_deref(), Some(&b"other"[..]));
}

#[test]
fn content_is_retained_up_to_64_mib() {
    assert_eq!(MAX_RETAINED_CONTENT, 64 * 1024 * 1024);
    let mut env = Env::new();
    let at_limit = env.add("limit.bin", "generated");
    let over_limit = env.add("large.bin", "generated");
    let limit = vec![1_u8; MAX_RETAINED_CONTENT as usize];
    env.create(at_limit, &limit).unwrap();
    assert_eq!(env.retained(&limit).map(|b| b.len()), Some(limit.len()));

    // Larger content is written and recorded as usual, but not retained.
    let large = vec![2_u8; MAX_RETAINED_CONTENT as usize + 1];
    let entries = env.history_len();
    env.create(over_limit, &large).unwrap();
    assert_eq!(env.recorded(over_limit), Some(digest(&large)));
    assert_eq!(env.history_len(), entries + 1);
    assert_eq!(env.retained(&large), None);
    assert_eq!(env.retained_count(), 1);
}

#[test]
fn content_that_was_not_retained_is_not_returned() {
    let mut env = Env::new();
    // Recorded through the write path without its bytes, as for content
    // recorded before content was retained.
    let artifact = env.add("old.txt", "generated");
    let json = format!(
        r#"{{"inputs": [], "operations": [{{"op": "record_artifact_content",
        "artifact": {{"id": "{artifact}"}}, "digest": "{}", "size_bytes": 3}}]}}"#,
        sha256(b"old")
    );
    let changes = ChangeSet::from_json(json.as_bytes()).unwrap();
    let (clock, ids) = (&mut env.clock, &mut env.ids);
    env.project
        .as_mut()
        .unwrap()
        .apply(&Source::user_edit(), &changes, clock, ids)
        .unwrap();
    assert_eq!(env.recorded(artifact), Some(digest(b"old")));
    assert_eq!(env.retained(b"old"), None);
    assert_eq!(env.retained_count(), 0);
}

#[test]
fn damaged_retained_content_is_reported_and_repaired_by_writing_it_again() {
    let mut env = Env::new();
    let artifact = env.add("a.txt", "generated");
    env.create(artifact, b"content").unwrap();
    let key = sha256(b"content");
    let damage = |env: &mut Env, sql: &str| {
        let raw = env.raw();
        // Damage that bypasses the table's checks, as a damaged file would.
        raw.execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        raw.execute(sql, [&key]).unwrap();
    };
    let assert_corrupt =
        |env: &mut Env, what: &str| match env.project().retained_content(&digest(b"content")) {
            Err(StoreError::Corrupt(message)) => {
                assert!(
                    message.contains(&key) && message.contains(what),
                    "{message}"
                )
            }
            other => panic!("damaged content was returned: {other:?}"),
        };

    // Same size, other bytes.
    damage(
        &mut env,
        "UPDATE content SET bytes = CAST('CONTENT' AS BLOB) WHERE digest = ?1",
    );
    assert_corrupt(&mut env, "digest");
    // Truncated, with the recorded size.
    damage(
        &mut env,
        "UPDATE content SET bytes = CAST('cont' AS BLOB) WHERE digest = ?1",
    );
    assert_corrupt(&mut env, "size");
    // Truncated, with a matching size.
    damage(
        &mut env,
        "UPDATE content SET bytes = CAST('cont' AS BLOB), size_bytes = 4 WHERE digest = ?1",
    );
    assert_corrupt(&mut env, "digest");

    // Writing the same content again replaces the damaged copy.
    let other = env.add("b.txt", "generated");
    env.create(other, b"content").unwrap();
    assert_eq!(env.retained(b"content").as_deref(), Some(&b"content"[..]));
    assert_eq!(env.retained_count(), 1);
}

#[test]
fn a_failing_content_save_leaves_no_partial_record() {
    let mut env = Env::new();
    let created = env.add("new.txt", "generated");
    let replaced = env.add("old.txt", "generated");
    env.create(replaced, b"version 1").unwrap();
    let before = (env.stored(), env.history_len(), env.retained_count());
    env.raw()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON content BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();

    // The content is saved last in the transaction: the document update and
    // the history entry are rolled back with it, and the files are restored.
    let error = env.create(created, b"new").unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    assert!(!env.files().join("new.txt").exists());
    let expected = env.recorded(replaced).unwrap();
    assert!(
        env.write(
            &generator(),
            replaced,
            b"version 2",
            WriteMode::Replace { expected }
        )
        .is_err()
    );
    assert_eq!(fs::read(env.files().join("old.txt")).unwrap(), b"version 1");
    assert_eq!(
        (env.stored(), env.history_len(), env.retained_count()),
        before
    );
    assert_eq!(env.recorded(created), None);
    assert!(env.staged().is_empty(), "{:?}", env.staged());

    // After the fault is removed, the content is saved with its record.
    env.raw().execute_batch("DROP TRIGGER fail;").unwrap();
    env.create(created, b"new").unwrap();
    assert_eq!(env.retained(b"new").as_deref(), Some(&b"new"[..]));
}

// ---------------------------------------------------------- rollback plans

fn apply(env: &mut Env, json: &str) {
    let changes = ChangeSet::from_json(json.as_bytes()).unwrap();
    let (clock, ids) = (&mut env.clock, &mut env.ids);
    env.project
        .as_mut()
        .unwrap()
        .apply(&Source::user_edit(), &changes, clock, ids)
        .unwrap();
}

/// Every row of the database and every file in the project directory apart
/// from the database files, read without the open project.
fn snapshot(env: &mut Env) -> (Vec<String>, Vec<String>) {
    let raw = env.raw();
    let mut rows = Vec::new();
    for sql in [
        "SELECT revision || ' ' || updated_at || ' ' || document FROM project_ir",
        "SELECT revision || ' ' || provenance || ' ' || ifnull(changes, '') || ' ' || previous || ' ' || state_digest FROM history ORDER BY revision",
        "SELECT digest || ' ' || size_bytes || ' ' || hex(bytes) FROM content ORDER BY digest",
    ] {
        let mut statement = raw.prepare(sql).unwrap();
        let found: Vec<String> = statement
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.extend(found);
    }
    fn walk(dir: &Path, prefix: &str, files: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{prefix}{}", entry.file_name().into_string().unwrap());
            let kind = entry.file_type().unwrap();
            if name.starts_with(DATABASE_FILE) {
                continue;
            } else if kind.is_symlink() {
                let target = fs::read_link(entry.path()).unwrap();
                files.push(format!("{name} -> {}", target.display()));
            } else if kind.is_dir() {
                files.push(format!("{name}/"));
                walk(&entry.path(), &format!("{name}/"), files);
            } else {
                files.push(format!(
                    "{name}: {}",
                    sha256(&fs::read(entry.path()).unwrap())
                ));
            }
        }
    }
    let mut files = Vec::new();
    walk(&env.directory(), "", &mut files);
    files.sort();
    (rows, files)
}

/// Plans a rollback and checks that planning changed neither the database,
/// nor a file, nor the open project.
#[track_caller]
fn plan(env: &mut Env, revision: i64) -> Result<RollbackPlan, StoreError> {
    let before = (snapshot(env), env.project().project().to_canonical_json());
    let plan = env.project().plan_rollback(revision);
    let after = (snapshot(env), env.project().project().to_canonical_json());
    assert_eq!(after, before, "planning changed something");
    plan
}

#[track_caller]
fn planned(env: &mut Env, revision: i64) -> RollbackPlan {
    plan(env, revision).unwrap()
}

/// The action and found file for `path`.
#[track_caller]
fn file(plan: &RollbackPlan, path: &str) -> (FileAction, FoundFile) {
    let file = plan
        .files
        .iter()
        .find(|f| f.path.as_str() == path)
        .unwrap_or_else(|| panic!("no plan for `{path}`: {:?}", plan.files));
    (file.action.clone(), file.found.clone())
}

fn path(path: &str) -> ProjectPath {
    ProjectPath::try_from(path.to_owned()).unwrap()
}

fn found(bytes: &[u8]) -> FoundFile {
    FoundFile::File {
        digest: digest(bytes),
        size_bytes: bytes.len() as u64,
    }
}

fn ids(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

/// Saves a restore of the state after `revision`, built with
/// `Project::restore`, together with its history entry, as a rollback will
/// save it. Files are not changed.
fn save_restore(env: &mut Env, revision: i64) {
    let project = env.project();
    let target = project.rebuild_state(revision).unwrap();
    let entries = project.history().unwrap();
    let mut previous = PreviousRevisions::new();
    for entry in &entries {
        previous
            .record_previous_versions(entry.previous.as_bytes())
            .unwrap();
    }
    let before = project.project().clone();
    let mut restored = before.clone();
    let registry = DomainRegistry::new();
    let provenance = restored
        .restore(
            &Source::user_restore(target.provenance),
            target.state.as_bytes(),
            &previous,
            &mut WriteEnv {
                registry: &registry,
                clock: &mut env.clock,
                ids: &mut env.ids,
            },
        )
        .unwrap();
    let next = entries.last().unwrap().revision + 1;
    let raw = env.raw();
    raw.execute(
        "UPDATE project_ir SET document = ?1, name = ?2, revision = ?3",
        rusqlite::params![
            restored.to_canonical_json(),
            restored.document().project.name.as_str(),
            next
        ],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO history (revision, provenance, changes, previous, state_digest)
         VALUES (?1, ?2, NULL, ?3, ?4)",
        rusqlite::params![
            next,
            provenance.to_string(),
            restored.previous_versions(&before),
            sha256(restored.to_state_json().as_bytes()),
        ],
    )
    .unwrap();
    env.reopen();
}

/// A project with a generated artifact `g.txt` written twice, a user-owned
/// artifact `u.txt`, a generated artifact `docs/new.txt`, and a requirement.
struct Scenario {
    env: Env,
    generated: ArtifactId,
    user: ArtifactId,
    added: ArtifactId,
}

fn scenario() -> Scenario {
    let mut env = Env::new(); // 1
    let generated = env.add("g.txt", "generated"); // 2
    env.write(&generator(), generated, b"one", WriteMode::Create)
        .unwrap(); // 3
    let user = env.add("u.txt", "user"); // 4
    env.create(user, b"mine").unwrap(); // 5
    let replace = WriteMode::Replace {
        expected: digest(b"one"),
    };
    env.write(&generator(), generated, b"two", replace).unwrap(); // 6
    let added = env.add("docs/new.txt", "generated"); // 7
    env.write(&generator(), added, b"new", WriteMode::Create)
        .unwrap(); // 8
    apply(
        &mut env,
        r#"{"inputs": [], "operations": [
        {"op": "set_project_info", "name": "Renamed", "description": null},
        {"op": "add_requirement", "kind": "functional", "priority": "must",
         "title": "Measure", "statement": "Measure it.",
         "origin": {"type": "user", "quote": "Measure."}, "acceptance": []}]}"#,
    ); // 9
    let replace = WriteMode::Replace {
        expected: digest(b"mine"),
    };
    env.write(&Source::user_edit(), user, b"edited", replace)
        .unwrap(); // 10
    assert_eq!(env.history_len(), 10);
    Scenario {
        env,
        generated,
        user,
        added,
    }
}

#[test]
fn a_rollback_plan_lists_record_and_file_changes() {
    let Scenario {
        mut env,
        generated,
        user,
        added,
    } = scenario();
    let requirement = env.project().project().document().requirements[0].id;
    let plan = planned(&mut env, 3);

    let entries = env.project().history().unwrap();
    assert_eq!(plan.current_revision, 10);
    assert_eq!(plan.current_digest, entries[9].state_digest);
    assert_eq!(plan.target.revision, 3);
    assert_eq!(plan.target.provenance, entries[2].provenance);
    assert_eq!(plan.target.state_digest, entries[2].state_digest);
    assert_eq!(plan.irreversible_actions, IrreversibleActions::NotRecorded);
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);

    assert_eq!(plan.records.parts, ["project"]);
    assert_eq!(plan.records.changed, [generated.to_string()]);
    assert_eq!(
        plan.records.removed,
        ids(&[added.to_string(), requirement.to_string()])
    );
    assert!(plan.records.returning.is_empty());
    // The user-owned artifact did not exist yet, and is kept.
    assert_eq!(
        plan.kept,
        [KeptArtifact {
            artifact: user,
            target: KeptTarget::Absent
        }]
    );

    // Files, ordered by path. The user-owned file is not touched.
    let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["docs/new.txt", "g.txt"]);
    assert_eq!(
        file(&plan, "g.txt"),
        (
            FileAction::Replace {
                recorded: digest(b"two"),
                content: digest(b"one")
            },
            found(b"two")
        )
    );
    assert_eq!(
        file(&plan, "docs/new.txt"),
        (
            FileAction::Remove {
                recorded: digest(b"new")
            },
            found(b"new")
        )
    );

    // Before the generated file was written, it did not exist; the
    // user-owned artifact existed with other content.
    let plan = planned(&mut env, 2);
    assert_eq!(
        file(&plan, "g.txt").0,
        FileAction::Remove {
            recorded: digest(b"two")
        }
    );
    let plan = planned(&mut env, 5);
    assert_eq!(plan.kept[0].target, KeptTarget::Different);
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
    // Unchanged files are listed as unchanged.
    let plan = planned(&mut env, 8);
    assert!(plan.records.changed.is_empty());
    assert_eq!(plan.records.removed, [requirement.to_string()]);
    assert!(
        plan.files.iter().all(|f| f.action == FileAction::Unchanged),
        "{:?}",
        plan.files
    );
}

#[test]
fn removed_records_and_files_return_in_a_plan() {
    let Scenario {
        mut env,
        generated,
        user,
        added,
    } = scenario();
    let requirement = env.project().project().document().requirements[0].id;
    // A saved rollback to revision 2 removed the requirement and
    // `docs/new.txt` and cleared the content of `g.txt`, but left the files.
    save_restore(&mut env, 2);
    assert!(env.project().project().document().requirements.is_empty());

    let plan = planned(&mut env, 10);
    assert_eq!(plan.records.changed, [generated.to_string()]);
    assert_eq!(
        plan.records.returning,
        ids(&[added.to_string(), requirement.to_string()])
    );
    assert!(plan.records.removed.is_empty());
    assert_eq!(
        plan.kept,
        [KeptArtifact {
            artifact: user,
            target: KeptTarget::Same
        }]
    );
    let create = |bytes: &[u8]| FileAction::Create {
        content: digest(bytes),
    };
    assert_eq!(file(&plan, "g.txt"), (create(b"two"), found(b"two")));
    assert_eq!(file(&plan, "docs/new.txt"), (create(b"new"), found(b"new")));
    // The files are still there, without recorded content: they are not
    // overwritten.
    let mut blockers = plan.blockers.clone();
    blockers.sort_by_key(|b| format!("{b:?}"));
    assert_eq!(
        blockers,
        [
            RollbackBlocker::Unrecorded {
                path: path("docs/new.txt"),
                found: digest(b"new")
            },
            RollbackBlocker::Unrecorded {
                path: path("g.txt"),
                found: digest(b"two")
            },
        ]
    );

    // Without them, the files can be created from retained content.
    fs::remove_file(env.files().join("g.txt")).unwrap();
    fs::remove_file(env.files().join("docs/new.txt")).unwrap();
    let plan = planned(&mut env, 10);
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
    assert_eq!(file(&plan, "g.txt"), (create(b"two"), FoundFile::Absent));
    assert_eq!(
        file(&plan, "docs/new.txt"),
        (create(b"new"), FoundFile::Absent)
    );
}

#[test]
fn external_file_changes_block_the_files_a_rollback_changes() {
    let Scenario { mut env, .. } = scenario();
    let g = env.files().join("g.txt");
    let recorded = digest(b"two");

    fs::write(&g, b"external").unwrap();
    let plan = planned(&mut env, 3);
    assert_eq!(file(&plan, "g.txt").1, found(b"external"));
    assert_eq!(
        plan.blockers,
        [RollbackBlocker::ExternallyModified {
            path: path("g.txt"),
            recorded: recorded.clone(),
            found: digest(b"external")
        }]
    );

    fs::remove_file(&g).unwrap();
    let plan = planned(&mut env, 3);
    assert_eq!(file(&plan, "g.txt").1, FoundFile::Absent);
    assert_eq!(
        plan.blockers,
        [RollbackBlocker::Missing {
            path: path("g.txt"),
            recorded: recorded.clone()
        }]
    );

    symlink(env.files().join("u.txt"), &g).unwrap();
    let plan = planned(&mut env, 3);
    assert!(
        matches!(&file(&plan, "g.txt").1, FoundFile::Unreadable(reason) if reason.contains("symbolic link")),
        "{:?}",
        plan.files
    );
    assert!(
        matches!(&plan.blockers[..], [RollbackBlocker::Unreadable { path, .. }] if path.as_str() == "g.txt"),
        "{:?}",
        plan.blockers
    );
    fs::remove_file(&g).unwrap();
    fs::write(&g, b"two").unwrap();

    // A changed file that the rollback does not change is reported, but
    // does not block it. A changed user-owned file never blocks.
    fs::write(env.files().join("docs/new.txt"), b"external").unwrap();
    fs::write(env.files().join("u.txt"), b"external").unwrap();
    let plan = planned(&mut env, 8);
    assert_eq!(
        file(&plan, "docs/new.txt"),
        (FileAction::Unchanged, found(b"external"))
    );
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
}

#[test]
fn content_that_is_not_retained_or_damaged_blocks_the_rollback() {
    let mut env = Env::new();
    let artifact = env.add("old.txt", "generated"); // 2
    // Recorded without retained content, as before content was retained.
    apply(
        &mut env,
        &format!(
            r#"{{"inputs": [], "operations": [{{"op": "record_artifact_content",
            "artifact": {{"id": "{artifact}"}}, "digest": "{}", "size_bytes": 3}}]}}"#,
            sha256(b"old")
        ),
    ); // 3
    fs::create_dir_all(env.files()).unwrap();
    fs::write(env.files().join("old.txt"), b"old").unwrap();
    let replace = WriteMode::Replace {
        expected: digest(b"old"),
    };
    env.write(&generator(), artifact, b"new", replace).unwrap(); // 4
    let plan = planned(&mut env, 3);
    assert_eq!(
        file(&plan, "old.txt").0,
        FileAction::Replace {
            recorded: digest(b"new"),
            content: digest(b"old")
        }
    );
    assert_eq!(
        plan.blockers,
        [RollbackBlocker::ContentNotRetained {
            path: path("old.txt"),
            content: digest(b"old")
        }]
    );

    // Retained, but damaged.
    let Scenario { mut env, .. } = scenario();
    let raw = env.raw();
    raw.execute_batch("PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    raw.execute(
        "UPDATE content SET bytes = CAST('ONE' AS BLOB) WHERE digest = ?1",
        [sha256(b"one")],
    )
    .unwrap();
    let plan = planned(&mut env, 3);
    assert!(
        matches!(&plan.blockers[..], [RollbackBlocker::ContentDamaged { path, content, .. }]
            if path.as_str() == "g.txt" && *content == digest(b"one")),
        "{:?}",
        plan.blockers
    );
}

#[test]
fn a_final_project_that_fails_the_checks_blocks_the_rollback() {
    let mut env = Env::new(); // 1
    env.add("Doc.txt", "generated"); // 2
    save_restore(&mut env, 1); // 3
    // A user-owned artifact with the same path, ignoring case, which the
    // rollback would keep next to the returning generated one.
    env.add("doc.txt", "user"); // 4
    let plan = planned(&mut env, 2);
    assert!(
        matches!(&plan.blockers[..], [RollbackBlocker::Project(reason)] if reason.contains("same path")),
        "{:?}",
        plan.blockers
    );
    assert_eq!(plan.records, Default::default());
    assert!(plan.files.is_empty());
    // Rolling back to the current state changes nothing.
    let plan = planned(&mut env, 4);
    assert!(
        matches!(&plan.blockers[..], [RollbackBlocker::Project(reason)] if reason.contains("already has")),
        "{:?}",
        plan.blockers
    );
}

#[test]
fn a_damaged_or_incomplete_history_is_reported() {
    let Scenario { mut env, .. } = scenario();
    let error = plan(&mut env, 11).unwrap_err();
    assert!(
        matches!(
            error,
            StoreError::Rebuild(RebuildError::UnknownRevision(11))
        ),
        "{error}"
    );
    let raw = env.raw();
    raw.execute(
        "UPDATE history SET state_digest = ?1 WHERE revision = 5",
        [sha256(b"another state")],
    )
    .unwrap();
    let error = plan(&mut env, 3).unwrap_err();
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::DigestMismatch(5))),
        "{error}"
    );
    raw.execute("DELETE FROM history WHERE revision = 7", [])
        .unwrap();
    let error = plan(&mut env, 3).unwrap_err();
    assert!(
        matches!(error, StoreError::Rebuild(RebuildError::MissingEntry(7))),
        "{error}"
    );
}

#[test]
fn a_plan_is_stale_when_the_project_or_a_file_changes() {
    let Scenario { mut env, .. } = scenario();
    let approved = planned(&mut env, 3);
    assert_eq!(planned(&mut env, 3), approved);

    // A changed file precondition.
    let g = env.files().join("g.txt");
    fs::write(&g, b"external").unwrap();
    assert_ne!(planned(&mut env, 3), approved);
    fs::write(&g, b"two").unwrap();
    assert_eq!(planned(&mut env, 3), approved);

    // Saved by another connection: this one is stale.
    let mut other = env.store().open(env.id()).unwrap();
    let changes = ChangeSet::from_json(
        br#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Other", "description": null}]}"#,
    )
    .unwrap();
    other
        .apply(&Source::user_edit(), &changes, &mut env.clock, &mut env.ids)
        .unwrap();
    other.close().unwrap();
    let error = plan(&mut env, 3).unwrap_err();
    assert!(matches!(error, StoreError::Conflict), "{error}");
    // After reopening, the plan names the new current state.
    env.reopen();
    let plan = planned(&mut env, 3);
    assert_eq!(plan.current_revision, 11);
    assert_ne!(plan.current_digest, approved.current_digest);
    assert_ne!(plan, approved);
}

// --------------------------------------------------------------- rollbacks

/// Runs an approved rollback.
fn roll_back(env: &mut Env, plan: &RollbackPlan) -> Result<ProvenanceId, StoreError> {
    let (clock, ids) = (&mut env.clock, &mut env.ids);
    env.project.as_mut().unwrap().rollback(plan, clock, ids)
}

/// Runs a rollback that must fail, and checks that it changed neither the
/// database, nor a file, nor the open project.
#[track_caller]
fn refused(env: &mut Env, plan: &RollbackPlan) -> StoreError {
    let before = (snapshot(env), env.project().project().to_canonical_json());
    let error = roll_back(env, plan).unwrap_err();
    let after = (snapshot(env), env.project().project().to_canonical_json());
    assert_eq!(after, before, "a refused rollback changed something");
    error
}

fn state_digest(env: &mut Env) -> Digest {
    digest(env.project().project().to_state_json().as_bytes())
}

/// Checks that the open project is the stored one, that it passes the
/// loading checks after a restart, and that its history ends with an entry
/// for its current state.
#[track_caller]
fn assert_saved(env: &mut Env) {
    let open = env.project().project().to_canonical_json();
    let (stored, revision) = env.stored();
    assert_eq!(stored, open);
    env.reopen();
    assert_eq!(env.project().project().to_canonical_json(), open);
    let entries = env.project().history().unwrap();
    let last = entries.last().unwrap();
    assert_eq!(last.revision, revision);
    assert_eq!(last.state_digest, state_digest(env));
}

#[test]
fn a_rollback_restores_the_records_and_adds_a_history_entry() {
    let Scenario {
        mut env,
        generated,
        user,
        added,
    } = scenario();
    let requirement = env.project().project().document().requirements[0].id;
    let (rows, files) = snapshot(&mut env);
    let plan = planned(&mut env, 8);
    let target_state = plan.target.state.clone();

    let provenance = roll_back(&mut env, &plan).unwrap();

    let document = env.project().project().document().clone();
    // The records of entry 8: the earlier name and no requirement.
    assert_eq!(document.project.name.as_str(), "Artifacts");
    assert!(document.requirements.is_empty());
    assert_eq!(document.project.provenance.modified, provenance);
    // The artifacts did not change, and the user-owned one keeps its
    // current content.
    assert_eq!(env.recorded(generated), Some(digest(b"two")));
    assert_eq!(env.recorded(added), Some(digest(b"new")));
    assert_eq!(env.recorded(user), Some(digest(b"edited")));
    // One new provenance record, by the user, naming the target state.
    let record = document.provenance.last().unwrap();
    assert_eq!(record.id, provenance);
    assert_eq!(record.actor, Actor::User {});
    assert_eq!(
        record.activity,
        Activity::Restore {
            target: plan.target.provenance
        }
    );
    // The state is the target state, apart from the project's provenance
    // and the user-owned artifact, which is kept as it is.
    let state: serde_json::Value =
        serde_json::from_str(&env.project().project().to_state_json()).unwrap();
    let mut target: serde_json::Value = serde_json::from_str(&target_state).unwrap();
    assert_eq!(state["artifacts"][1]["id"], user.to_string());
    assert_ne!(target["artifacts"][1], state["artifacts"][1]);
    target["artifacts"][1] = state["artifacts"][1].clone();
    target["project"]["provenance"] = state["project"]["provenance"].clone();
    assert_eq!(state, target);

    // One history entry without a change set; no file and no retained
    // content changed.
    let entries = env.project().history().unwrap();
    assert_eq!(entries.len(), 11);
    let entry = &entries[10];
    assert_eq!(entry.revision, 11);
    assert_eq!(entry.provenance, provenance);
    assert_eq!(entry.changes, None);
    let (rows_after, files_after) = snapshot(&mut env);
    assert_eq!(files_after, files);
    assert_eq!(rows_after[rows_after.len() - 3..], rows[rows.len() - 3..]);
    assert_saved(&mut env);

    // The states before the rollback can still be rebuilt, and the rollback
    // can itself be rolled back: the requirement returns.
    assert_eq!(
        env.project().rebuild_state(10).unwrap().state_digest,
        entries[9].state_digest
    );
    let plan = planned(&mut env, 10);
    assert_eq!(plan.records.returning, [requirement.to_string()]);
    roll_back(&mut env, &plan).unwrap();
    let document = env.project().project().document().clone();
    assert_eq!(document.project.name.as_str(), "Renamed");
    assert_eq!(document.requirements.len(), 1);
    assert_eq!(document.requirements[0].id, requirement);
    // It continues from its highest earlier revision.
    assert_eq!(document.requirements[0].provenance.rev, 2);
    assert_eq!(env.history_len(), 12);
    assert_saved(&mut env);
}

#[test]
fn records_can_be_rolled_back_to_every_earlier_entry() {
    // A sequence of record changes without artifact content.
    fn sequence() -> Env {
        let mut env = Env::new(); // 1
        apply(
            &mut env,
            r#"{"inputs": [], "operations": [
            {"op": "add_requirement", "kind": "functional", "priority": "must",
             "title": "Measure", "statement": "Measure it.",
             "origin": {"type": "user", "quote": "Measure."}, "acceptance": []}]}"#,
        ); // 2
        let requirement = env.project().project().document().requirements[0].id;
        apply(
            &mut env,
            &format!(
                r#"{{"inputs": [], "operations": [
                {{"op": "edit_requirement", "requirement": {{"id": "{requirement}"}},
                 "kind": "constraint", "priority": "should", "title": "Measure often",
                 "statement": "Measure it often.", "origin": {{"type": "user", "quote": "Measure."}},
                 "acceptance": []}}]}}"#
            ),
        ); // 3
        env.add("plan.txt", "generated"); // 4
        apply(
            &mut env,
            &format!(
                r#"{{"inputs": [], "operations": [
                {{"op": "decide_requirement", "requirement": {{"id": "{requirement}"}}, "decision": "confirm"}},
                {{"op": "set_project_info", "name": "Renamed", "description": "Changed."}}]}}"#
            ),
        ); // 5
        assert_eq!(env.history_len(), 5);
        env
    }

    for revision in 1..5 {
        let mut env = sequence();
        let plan = planned(&mut env, revision);
        assert!(plan.blockers.is_empty(), "{revision}: {:?}", plan.blockers);
        roll_back(&mut env, &plan).unwrap();
        assert_saved(&mut env);
        // The result is the target state apart from the provenance of the
        // records the rollback changed.
        let state = env.project().project().to_state_json();
        let target = plan.target.state;
        let strip = |json: &str| {
            let mut value: serde_json::Value = serde_json::from_str(json).unwrap();
            strip_provenance(&mut value);
            value
        };
        assert_eq!(strip(&state), strip(&target), "entry {revision}");
        // Rolling back again to the state before the rollback restores it,
        // apart from provenance, too.
        let before = env.project().history().unwrap()[4].clone();
        let plan = planned(&mut env, 5);
        roll_back(&mut env, &plan).unwrap();
        assert_saved(&mut env);
        assert_eq!(
            env.project().project().document().project.name.as_str(),
            "Renamed",
            "{revision}"
        );
        assert_ne!(state_digest(&mut env), before.state_digest);
    }
    // The current state cannot be the target.
    let mut env = sequence();
    let plan = planned(&mut env, 5);
    assert!(matches!(
        refused(&mut env, &plan),
        StoreError::RollbackBlocked(_)
    ));
}

/// Removes every `provenance` member, recursively.
fn strip_provenance(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("provenance");
            map.values_mut().for_each(strip_provenance);
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(strip_provenance),
        _ => {}
    }
}

#[test]
fn a_rollback_runs_only_with_a_plan_that_still_matches() {
    let Scenario { mut env, .. } = scenario();
    let approved = planned(&mut env, 8);

    // A file the rollback does not change was changed outside Text2Create.
    let g = env.files().join("g.txt");
    fs::write(&g, b"external").unwrap();
    let error = refused(&mut env, &approved);
    assert!(matches!(error, StoreError::RollbackOutdated), "{error}");
    fs::write(&g, b"two").unwrap();

    // The project changed after the plan was made.
    apply(
        &mut env,
        r#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Later", "description": null}]}"#,
    );
    let error = refused(&mut env, &approved);
    assert!(matches!(error, StoreError::RollbackOutdated), "{error}");

    // Saved by another connection: nothing is changed.
    let approved = planned(&mut env, 8);
    let mut other = env.store().open(env.id()).unwrap();
    let changes = ChangeSet::from_json(
        br#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Other", "description": null}]}"#,
    )
    .unwrap();
    other
        .apply(&Source::user_edit(), &changes, &mut env.clock, &mut env.ids)
        .unwrap();
    other.close().unwrap();
    let error = refused(&mut env, &approved);
    assert!(matches!(error, StoreError::Conflict), "{error}");
    env.reopen();
    let plan = planned(&mut env, 8);
    roll_back(&mut env, &plan).unwrap();
    assert_eq!(
        env.project().project().document().project.name.as_str(),
        "Artifacts"
    );
}

/// Checks that every file in `files/` belongs to an artifact of the open
/// project and has its recorded content, that every artifact with recorded
/// content has its file, and that `.staging/` is empty.
#[track_caller]
fn assert_files_match_records(env: &mut Env) {
    let document = env.project().project().document().clone();
    let (_, files) = snapshot(env);
    let mut expected: Vec<String> = document
        .artifacts
        .iter()
        .filter_map(|a| {
            let content = a.content.as_ref()?;
            Some(format!(
                "{FILES_DIRECTORY}/{}: {}",
                a.path.as_str(),
                content.digest.as_str()
            ))
        })
        .collect();
    expected.sort();
    let found: Vec<&String> = files
        .iter()
        .filter(|f| f.starts_with(&format!("{FILES_DIRECTORY}/")) && !f.ends_with('/'))
        .collect();
    assert_eq!(found, expected.iter().collect::<Vec<_>>());
    assert!(env.staged().is_empty(), "{:?}", env.staged());
    assert_eq!(env.project().interrupted_rollback().unwrap(), None);
}

#[test]
fn a_rollback_restores_artifact_files_and_their_records() {
    let Scenario {
        mut env,
        generated,
        user,
        added,
    } = scenario();
    let plan = planned(&mut env, 3);
    assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
    roll_back(&mut env, &plan).unwrap();

    // `g.txt` has its earlier content, `docs/new.txt` is removed with its
    // artifact, and the user-owned file is kept.
    let files = env.files();
    assert_eq!(fs::read(files.join("g.txt")).unwrap(), b"one");
    assert!(!files.join("docs/new.txt").exists());
    assert_eq!(fs::read(files.join("u.txt")).unwrap(), b"edited");
    assert_eq!(env.recorded(generated), Some(digest(b"one")));
    assert_eq!(env.recorded(user), Some(digest(b"edited")));
    let document = env.project().project().document().clone();
    assert!(document.artifacts.iter().all(|a| a.id != added));
    assert!(matches!(env.status(generated), ArtifactStatus::Unchanged));
    assert_eq!(env.history_len(), 11);
    // The removed content stays retained.
    assert_eq!(env.retained(b"new").as_deref(), Some(&b"new"[..]));
    assert_files_match_records(&mut env);
    assert_saved(&mut env);

    // Rolling the rollback back brings both files back.
    let plan = planned(&mut env, 10);
    roll_back(&mut env, &plan).unwrap();
    let files = env.files();
    assert_eq!(fs::read(files.join("g.txt")).unwrap(), b"two");
    assert_eq!(fs::read(files.join("docs/new.txt")).unwrap(), b"new");
    assert_eq!(env.recorded(added), Some(digest(b"new")));
    assert_files_match_records(&mut env);
    assert_saved(&mut env);
}

#[test]
fn every_earlier_entry_can_be_rolled_back_with_its_files() {
    for revision in 1..=8 {
        let Scenario { mut env, user, .. } = scenario();
        let plan = planned(&mut env, revision);
        assert!(plan.blockers.is_empty(), "{revision}: {:?}", plan.blockers);
        roll_back(&mut env, &plan).unwrap();
        assert_files_match_records(&mut env);
        assert_saved(&mut env);
        // The user-owned file is never touched.
        assert_eq!(
            fs::read(env.files().join("u.txt")).unwrap(),
            b"edited",
            "{revision}"
        );
        assert_eq!(env.recorded(user), Some(digest(b"edited")), "{revision}");
        assert_eq!(env.history_len(), 11, "{revision}");
    }
}

#[test]
fn blocked_rollbacks_are_refused() {
    let Scenario { mut env, .. } = scenario();
    // With a file changed outside Text2Create, the plan has a blocker.
    fs::write(env.files().join("g.txt"), b"external").unwrap();
    let plan = planned(&mut env, 3);
    let error = refused(&mut env, &plan);
    assert!(
        matches!(&error, StoreError::RollbackBlocked(blockers) if blockers == &plan.blockers),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("`g.txt` was changed outside Text2Create"),
        "{error}"
    );
}

#[test]
fn a_file_too_large_to_keep_blocks_the_rollback() {
    let mut env = Env::new(); // 1
    let large = env.add("large.bin", "generated"); // 2
    let bytes = vec![3_u8; MAX_RETAINED_CONTENT as usize + 1];
    env.create(large, &bytes).unwrap(); // 3
    let plan = planned(&mut env, 2);
    assert_eq!(
        plan.blockers,
        [RollbackBlocker::TooLargeToKeep {
            path: path("large.bin"),
            size_bytes: bytes.len() as u64
        }]
    );
    assert!(matches!(
        refused(&mut env, &plan),
        StoreError::RollbackBlocked(_)
    ));
}

#[test]
fn a_failed_save_changes_nothing_and_the_rollback_can_be_retried() {
    let Scenario { mut env, .. } = scenario();
    let plan = planned(&mut env, 8);
    env.raw()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON history BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let error = refused(&mut env, &plan);
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    env.raw().execute_batch("DROP TRIGGER fail;").unwrap();
    roll_back(&mut env, &plan).unwrap();
    assert_eq!(env.history_len(), 11);
    assert_saved(&mut env);

    // The same with files: they are put back, and the journal is deleted.
    let Scenario { mut env, .. } = scenario();
    let plan = planned(&mut env, 3);
    env.raw()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON history BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let error = refused(&mut env, &plan);
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    assert_eq!(env.project().interrupted_rollback().unwrap(), None);
    // A failing journal leaves everything as it was, too.
    env.raw()
        .execute_batch(
            "DROP TRIGGER fail; CREATE TRIGGER fail BEFORE INSERT ON rollback_journal BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let error = refused(&mut env, &plan);
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    env.raw().execute_batch("DROP TRIGGER fail;").unwrap();
    roll_back(&mut env, &plan).unwrap();
    assert_files_match_records(&mut env);
    assert_saved(&mut env);
}

/// Records the file at `path` as a program's output of kind `kind`.
fn record_output(env: &mut Env, path: &str, kind: &str) -> Result<ArtifactId, StoreError> {
    // A task run's source needs a plan; the orchestrator's tests use one.
    let source = Source::system_import(Text::try_from("test.render".to_owned()).unwrap());
    let kind = text2create_ir::scalar::Kind::try_from(kind.to_owned()).unwrap();
    env.project.as_mut().unwrap().record_output(
        &source,
        &ProjectPath::try_from(path.to_owned()).unwrap(),
        kind,
        Vec::new(),
        &mut env.clock,
        &mut env.ids,
    )
}

#[test]
fn a_program_output_is_recorded_as_an_artifact_of_the_tool() {
    let mut env = Env::new();
    let files = env.files();
    fs::create_dir_all(files.join("models")).unwrap();
    fs::write(files.join("models/box.stl"), b"solid a").unwrap();

    let id = record_output(&mut env, "models/box.stl", "core.document").unwrap();
    let artifact = env
        .project()
        .project()
        .document()
        .artifacts
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .unwrap();
    assert_eq!(artifact.kind.as_str(), "core.document");
    assert_eq!(
        artifact.ownership,
        text2create_ir::model::Ownership::ToolOutput
    );
    assert_eq!(
        artifact.content.as_ref().unwrap().digest,
        digest(b"solid a")
    );
    let record = env
        .project()
        .project()
        .document()
        .provenance
        .iter()
        .find(|p| p.id == artifact.provenance.modified)
        .cloned()
        .unwrap();
    assert!(
        matches!(&record.actor, Actor::System { component } if component.as_str() == "test.render")
    );
    assert!(matches!(record.activity, Activity::Import {}));
    // The file is recorded as it is, not rewritten.
    assert_eq!(fs::read(files.join("models/box.stl")).unwrap(), b"solid a");

    // A later run that writes other content records it.
    fs::write(files.join("models/box.stl"), b"solid b").unwrap();
    assert_eq!(
        record_output(&mut env, "models/box.stl", "core.document").unwrap(),
        id
    );
    let content = env
        .project()
        .project()
        .document()
        .artifacts
        .iter()
        .find(|a| a.id == id)
        .and_then(|a| a.content.clone())
        .unwrap();
    assert_eq!(content.digest, digest(b"solid b"));
    assert_eq!(env.project().read_artifact(id).unwrap().bytes, b"solid b");
}

#[test]
fn a_missing_linked_or_other_output_is_not_recorded() {
    let mut env = Env::new();
    let files = env.files();
    fs::create_dir_all(files.join("models")).unwrap();
    let before = env.project().project().document().artifacts.len();
    assert!(matches!(
        record_output(&mut env, "models/missing.stl", "core.document"),
        Err(StoreError::Artifact(ArtifactError::Missing { .. }))
    ));

    let outside = env.dir.0.join("outside.stl");
    fs::write(&outside, b"secret").unwrap();
    symlink(&outside, files.join("models/link.stl")).unwrap();
    assert!(matches!(
        record_output(&mut env, "models/link.stl", "core.document"),
        Err(StoreError::Artifact(ArtifactError::SymbolicLink { .. }))
    ));

    // A file the project records as another kind.
    let artifact = env.add("models/doc.stl", "generated");
    env.create(artifact, b"text").unwrap();
    assert!(matches!(
        record_output(&mut env, "models/doc.stl", "test.mesh"),
        Err(StoreError::Artifact(ArtifactError::OtherKind { kind, .. })) if kind.as_str() == "core.document"
    ));
    assert_eq!(
        env.project().project().document().artifacts.len(),
        before + 1
    );
}
