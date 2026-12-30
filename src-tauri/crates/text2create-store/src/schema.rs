//! Database identification and schema migrations.
//!
//! A project database is identified by its SQLite `application_id`, and its
//! schema version is the SQLite `user_version`. Migrations are ordered SQL
//! scripts compiled into the application; migration `n` (1-based) upgrades
//! the schema from version `n - 1` to `n`. They run automatically when a
//! project is opened, all in one transaction, so a failing migration leaves
//! the database unchanged.

use crate::StoreError;
use rusqlite::{Connection, TransactionBehavior};
use std::path::Path;

/// `application_id` of Text2Create project databases (ASCII `T2CP`).
pub const APPLICATION_ID: i32 = 0x5432_4350;

/// Schema migrations, in order. Never edit a released migration; add a new one.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: the Project IR document in canonical JSON. `project_id`, `name`, and
    // `updated_at` duplicate document fields so that projects can be listed
    // without loading them; they are written in the same transaction.
    // `revision` counts saves and detects concurrent writers.
    "CREATE TABLE project_ir (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        project_id TEXT NOT NULL,
        name TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK (revision >= 1),
        document TEXT NOT NULL
    ) STRICT;",
    // 2: the project history (ADR-0018), one entry per save, written in the
    // same transaction as the document. `revision` is the `project_ir`
    // revision the save produced; `provenance` the provenance record of the
    // change; `changes` its change set with the operations in their original
    // order (NULL for a save that is not a change set, such as the creation);
    // `previous` the previous versions of what it changed
    // (`Project::previous_versions`); and `state_digest` the SHA-256 digest of
    // the resulting state (`Project::to_state_json`).
    "CREATE TABLE history (
        revision INTEGER PRIMARY KEY CHECK (revision >= 1),
        provenance TEXT NOT NULL UNIQUE,
        changes TEXT,
        previous TEXT NOT NULL,
        state_digest TEXT NOT NULL
    ) STRICT;",
    // 3: retained artifact content (ADR-0018), keyed by its SHA-256 digest so
    // that each content is stored once. Written in the same transaction as
    // the save that records it. At most 64 MiB (`MAX_RETAINED_CONTENT`).
    "CREATE TABLE content (
        digest TEXT PRIMARY KEY CHECK (
            length(digest) = 71
            AND substr(digest, 1, 7) = 'sha256:'
            AND substr(digest, 8) NOT GLOB '*[^0-9a-f]*'
        ),
        size_bytes INTEGER NOT NULL CHECK (size_bytes BETWEEN 0 AND 67108864),
        bytes BLOB NOT NULL CHECK (length(bytes) = size_bytes)
    ) STRICT;",
    // 4: the journal of a rollback that changes artifact files (ADR-0018).
    // One row per file the rollback changes, by artifact path: the artifact
    // and the digest of the file's content before and after the rollback, or
    // NULL if there is no file. The rows are written, together with the content before, before
    // any file is changed, and deleted in the transaction that saves the
    // restored document. Rows found when a project is opened mean that the
    // rollback was interrupted before it was saved.
    "CREATE TABLE rollback_journal (
        path TEXT PRIMARY KEY,
        artifact TEXT NOT NULL,
        before TEXT,
        after TEXT,
        CHECK (before IS NOT NULL OR after IS NOT NULL),
        CHECK (before IS NULL OR after IS NULL OR before != after)
    ) STRICT;",
    // 5: run approvals and the audit log of tool runs (ADR-0034), outside
    // the Project IR. `approvals` holds the user's decision about one run
    // request, named by the SHA-256 digest of `description`, the request as
    // the user saw it; `used_at` is set when a run takes the decision, and a
    // request has at most one unused decision. `audit_log` is append-only:
    // what the execution broker did or refused, in order.
    "CREATE TABLE approvals (
        id INTEGER PRIMARY KEY,
        plan TEXT NOT NULL,
        task TEXT NOT NULL,
        request TEXT NOT NULL,
        description TEXT NOT NULL,
        decision TEXT NOT NULL CHECK (decision IN ('approved', 'rejected')),
        decided_at TEXT NOT NULL,
        used_at TEXT
    ) STRICT;
    CREATE UNIQUE INDEX approvals_unused ON approvals (request) WHERE used_at IS NULL;
    CREATE TABLE audit_log (
        sequence INTEGER PRIMARY KEY AUTOINCREMENT,
        at TEXT NOT NULL,
        plan TEXT NOT NULL,
        task TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (
            kind IN ('refused', 'approved', 'rejected', 'started', 'finished')
        ),
        request TEXT,
        reason TEXT,
        exit_code INTEGER,
        CHECK ((kind = 'refused') = (request IS NULL)),
        CHECK ((kind = 'refused') = (reason IS NOT NULL)),
        CHECK (kind = 'finished' OR exit_code IS NULL)
    ) STRICT;",
    // 6: executions of plans and their task runs (ADR-0035), outside the
    // Project IR. At most one execution is unfinished. A task run is one
    // attempt of a task: `position` is the task's position in the plan, and
    // a retry adds a row with the next `attempt`. `request` is the digest of
    // the run request once one was made, and `reason` explains a run that
    // failed, was cancelled, or was skipped.
    "CREATE TABLE executions (
        id INTEGER PRIMARY KEY,
        plan TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('running', 'paused', 'finished')),
        started_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    ) STRICT;
    CREATE UNIQUE INDEX executions_unfinished ON executions ((1)) WHERE state != 'finished';
    CREATE TABLE task_runs (
        id TEXT PRIMARY KEY,
        execution INTEGER NOT NULL REFERENCES executions (id),
        task TEXT NOT NULL,
        position INTEGER NOT NULL CHECK (position >= 0),
        attempt INTEGER NOT NULL CHECK (attempt >= 1),
        state TEXT NOT NULL CHECK (state IN (
            'pending', 'waiting_for_approval', 'running', 'succeeded', 'failed', 'cancelled', 'skipped'
        )),
        request TEXT,
        reason TEXT,
        updated_at TEXT NOT NULL,
        UNIQUE (execution, task, attempt),
        CHECK (state = 'failed'
            OR (state IN ('waiting_for_approval', 'running', 'succeeded')) = (request IS NOT NULL)),
        CHECK ((state IN ('failed', 'cancelled', 'skipped')) = (reason IS NOT NULL))
    ) STRICT;",
];

/// The schema version this build creates and reads.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// Per-connection settings. WAL keeps readers consistent during writes, and
/// `synchronous = FULL` makes every committed transaction durable.
pub(crate) fn configure(connection: &Connection) -> Result<(), StoreError> {
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(StoreError::Corrupt(format!(
            "could not enable write-ahead logging (journal mode `{mode}`)"
        )));
    }
    connection.pragma_update(None, "synchronous", "FULL")?;
    Ok(())
}

/// The `application_id` and `user_version` of a database.
pub(crate) fn header(connection: &Connection) -> Result<(i32, u32), StoreError> {
    let application_id: i32 = connection.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let version = u32::try_from(version)
        .map_err(|_| StoreError::Corrupt(format!("invalid schema version {version}")))?;
    Ok((application_id, version))
}

/// Checks that `connection` is a Text2Create project database whose schema
/// this build can read, without modifying it.
pub(crate) fn check_header(connection: &Connection, path: &Path) -> Result<u32, StoreError> {
    let (application_id, version) = header(connection)?;
    if application_id != APPLICATION_ID || version == 0 {
        return Err(StoreError::NotAProject(path.to_owned()));
    }
    if version > SCHEMA_VERSION {
        return Err(StoreError::NewerSchema {
            found: version,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(version)
}

/// Initializes an empty database with the current schema.
pub(crate) fn initialize(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    run(&transaction, MIGRATIONS, 0)?;
    transaction.commit()?;
    Ok(())
}

/// Upgrades an existing project database to the current schema.
pub(crate) fn migrate(connection: &mut Connection, path: &Path) -> Result<(), StoreError> {
    migrate_with(connection, path, MIGRATIONS)
}

fn migrate_with(
    connection: &mut Connection,
    path: &Path,
    migrations: &[&str],
) -> Result<(), StoreError> {
    let supported = migrations.len() as u32;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read the header inside the write transaction, so that a concurrent
    // migration cannot run the same steps twice.
    let (application_id, version) = header(&transaction)?;
    if application_id != APPLICATION_ID || version == 0 {
        return Err(StoreError::NotAProject(path.to_owned()));
    }
    if version > supported {
        return Err(StoreError::NewerSchema {
            found: version,
            supported,
        });
    }
    if version < supported {
        run(&transaction, migrations, version)?;
        transaction.commit()?;
    }
    Ok(())
}

/// Runs the migrations after `from` and sets `user_version`, inside the
/// caller's transaction.
fn run(connection: &Connection, migrations: &[&str], from: u32) -> Result<(), StoreError> {
    for (index, sql) in migrations.iter().enumerate().skip(from as usize) {
        connection.execute_batch(sql)?;
        connection.pragma_update(None, "user_version", index as i64 + 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A migration after the current schema version.
    const NEXT: &str = "ALTER TABLE project_ir ADD COLUMN note TEXT;";

    fn with(more: &[&'static str]) -> Vec<&'static str> {
        [MIGRATIONS, more].concat()
    }

    fn database() -> Connection {
        let mut connection = Connection::open_in_memory().unwrap();
        initialize(&mut connection).unwrap();
        connection
    }

    fn columns(connection: &Connection) -> Vec<String> {
        table_columns(connection, "project_ir")
    }

    fn table_columns(connection: &Connection, table: &str) -> Vec<String> {
        let mut statement = connection
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn initialize_sets_the_header_and_current_schema() {
        let connection = database();
        assert_eq!(
            header(&connection).unwrap(),
            (APPLICATION_ID, SCHEMA_VERSION)
        );
        assert!(columns(&connection).contains(&"document".to_owned()));
    }

    #[test]
    fn migrations_upgrade_once_and_record_the_version() {
        let mut connection = database();
        let path = Path::new("test");
        migrate_with(&mut connection, path, &with(&[NEXT])).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION + 1);
        assert!(columns(&connection).contains(&"note".to_owned()));
        // Running again is a no-op.
        migrate_with(&mut connection, path, &with(&[NEXT])).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION + 1);
    }

    #[test]
    fn a_failing_migration_leaves_the_database_unchanged() {
        let mut connection = database();
        let broken = with(&[NEXT, "THIS IS NOT SQL;"]);
        assert!(migrate_with(&mut connection, Path::new("test"), &broken).is_err());
        // Neither of the two new migrations was applied.
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert!(!columns(&connection).contains(&"note".to_owned()));
    }

    #[test]
    fn a_database_from_before_the_history_gets_an_empty_history() {
        let mut connection = Connection::open_in_memory().unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        run(&transaction, &MIGRATIONS[..1], 0).unwrap();
        transaction.commit().unwrap();
        assert!(table_columns(&connection, "history").is_empty());

        migrate(&mut connection, Path::new("test")).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert_eq!(
            table_columns(&connection, "history"),
            [
                "revision",
                "provenance",
                "changes",
                "previous",
                "state_digest"
            ]
        );
        let entries: i64 = connection
            .query_row("SELECT count(*) FROM history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(entries, 0);
    }

    #[test]
    fn a_database_from_before_retained_content_gets_an_empty_content_table() {
        let mut connection = Connection::open_in_memory().unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        run(&transaction, &MIGRATIONS[..2], 0).unwrap();
        transaction.commit().unwrap();
        assert!(table_columns(&connection, "content").is_empty());

        migrate(&mut connection, Path::new("test")).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert_eq!(
            table_columns(&connection, "content"),
            ["digest", "size_bytes", "bytes"]
        );
        let entries: i64 = connection
            .query_row("SELECT count(*) FROM content", [], |r| r.get(0))
            .unwrap();
        assert_eq!(entries, 0);
    }

    #[test]
    fn a_database_from_before_the_rollback_journal_gets_an_empty_journal() {
        let mut connection = Connection::open_in_memory().unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        run(&transaction, &MIGRATIONS[..3], 0).unwrap();
        transaction.commit().unwrap();
        assert!(table_columns(&connection, "rollback_journal").is_empty());

        migrate(&mut connection, Path::new("test")).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert_eq!(
            table_columns(&connection, "rollback_journal"),
            ["path", "artifact", "before", "after"]
        );
        let rows: i64 = connection
            .query_row("SELECT count(*) FROM rollback_journal", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
        // A row must name a change.
        for (before, after) in [(None, None), (Some("a"), Some("a"))] {
            assert!(
                connection
                    .execute(
                        "INSERT INTO rollback_journal (path, artifact, before, after) VALUES ('p', 'a', ?1, ?2)",
                        rusqlite::params![before, after],
                    )
                    .is_err()
            );
        }
    }

    #[test]
    fn a_database_from_before_run_records_gets_empty_approvals_and_audit_log() {
        let mut connection = Connection::open_in_memory().unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        run(&transaction, &MIGRATIONS[..4], 0).unwrap();
        transaction.commit().unwrap();
        assert!(table_columns(&connection, "approvals").is_empty());

        migrate(&mut connection, Path::new("test")).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert_eq!(
            table_columns(&connection, "approvals"),
            [
                "id",
                "plan",
                "task",
                "request",
                "description",
                "decision",
                "decided_at",
                "used_at"
            ]
        );
        assert_eq!(
            table_columns(&connection, "audit_log"),
            [
                "sequence",
                "at",
                "plan",
                "task",
                "kind",
                "request",
                "reason",
                "exit_code"
            ]
        );
        // An entry must have the columns of its kind.
        for (kind, request, reason, exit_code) in [
            ("refused", Some("r"), Some("why"), None),
            ("refused", None, None, None),
            ("started", None, None, None),
            ("started", Some("r"), Some("why"), None),
            ("started", Some("r"), None, Some(0)),
            ("other", Some("r"), None, None),
        ] {
            assert!(
                connection
                    .execute(
                        "INSERT INTO audit_log (at, plan, task, kind, request, reason, exit_code)
                         VALUES ('t', 'p', 't', ?1, ?2, ?3, ?4)",
                        rusqlite::params![kind, request, reason, exit_code],
                    )
                    .is_err(),
                "{kind} {request:?} {reason:?} {exit_code:?}"
            );
        }
        // Two unused decisions about one request are refused.
        let insert =
            "INSERT INTO approvals (plan, task, request, description, decision, decided_at)
                      VALUES ('p', 't', 'r', '{}', 'approved', 't')";
        connection.execute(insert, []).unwrap();
        assert!(connection.execute(insert, []).is_err());
    }

    #[test]
    fn a_database_from_before_executions_gets_empty_execution_tables() {
        let mut connection = Connection::open_in_memory().unwrap();
        let transaction = connection.transaction().unwrap();
        transaction
            .pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        run(&transaction, &MIGRATIONS[..5], 0).unwrap();
        transaction.commit().unwrap();
        assert!(table_columns(&connection, "executions").is_empty());

        migrate(&mut connection, Path::new("test")).unwrap();
        assert_eq!(header(&connection).unwrap().1, SCHEMA_VERSION);
        assert_eq!(
            table_columns(&connection, "task_runs"),
            [
                "id",
                "execution",
                "task",
                "position",
                "attempt",
                "state",
                "request",
                "reason",
                "updated_at"
            ]
        );
        // At most one execution is unfinished.
        let execution = |state: &str| {
            connection.execute(
                "INSERT INTO executions (plan, state, started_at, updated_at) VALUES ('p', ?1, 't', 't')",
                [state],
            )
        };
        execution("finished").unwrap();
        execution("finished").unwrap();
        execution("running").unwrap();
        assert!(execution("paused").is_err());
        // A task run must have the columns of its state.
        for (state, request, reason) in [
            ("pending", Some("r"), None),
            ("running", None, None),
            ("succeeded", None, None),
            ("failed", None, None),
            ("skipped", None, None),
            ("cancelled", Some("r"), Some("why")),
            ("other", None, None),
        ] {
            assert!(
                connection
                    .execute(
                        "INSERT INTO task_runs (id, execution, task, position, attempt, state, request, reason, updated_at)
                         VALUES ('run', 3, 't', 0, 1, ?1, ?2, ?3, 't')",
                        rusqlite::params![state, request, reason],
                    )
                    .is_err(),
                "{state} {request:?} {reason:?}"
            );
        }
        for (id, state, request, reason) in [
            ("a", "failed", None, Some("why")),
            ("b", "failed", Some("r"), Some("why")),
            ("c", "running", Some("r"), None),
        ] {
            connection
                .execute(
                    "INSERT INTO task_runs (id, execution, task, position, attempt, state, request, reason, updated_at)
                     VALUES (?1, 3, ?1, 0, 1, ?2, ?3, ?4, 't')",
                    rusqlite::params![id, state, request, reason],
                )
                .unwrap();
        }
    }

    #[test]
    fn newer_or_foreign_databases_are_refused_without_changes() {
        let mut connection = database();
        connection.pragma_update(None, "user_version", 7).unwrap();
        assert!(matches!(
            migrate(&mut connection, Path::new("test")),
            Err(StoreError::NewerSchema {
                found: 7,
                supported: SCHEMA_VERSION
            })
        ));
        assert_eq!(header(&connection).unwrap().1, 7);
        let mut foreign = Connection::open_in_memory().unwrap();
        foreign
            .execute_batch("CREATE TABLE t (x); PRAGMA user_version = 1;")
            .unwrap();
        assert!(matches!(
            migrate(&mut foreign, Path::new("test")),
            Err(StoreError::NotAProject(_))
        ));
    }
}
