//! Rebuilding earlier states of a project from its history (ADR-0018).
//!
//! The state after a history entry is rebuilt from the current project by
//! undoing every later entry, newest first, with the previous versions it
//! recorded ([`Project::state_before`]). The current state and every rebuilt
//! state must match the digest of its entry, and the rebuilt state must pass
//! the complete loading checks. Nothing is changed: rebuilding only reads.
//!
//! A migration is a boundary. Its entry records no previous versions, because
//! the state before it is in the format and domain versions of its time, so
//! the state after a migration entry can be rebuilt, but no state before it.
//! Previous versions recorded before a migration are never read as states of
//! the current versions.

use crate::artifacts::digest_bytes;
use crate::{HistoryEntry, OpenProject, StoreError};
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::ProvenanceId;
use text2create_ir::model::Activity;
use text2create_ir::scalar::Digest;
use text2create_ir::{LoadError, Project, StateError};

/// Why the state of a history entry could not be rebuilt. Nothing was changed.
#[derive(Debug, thiserror::Error)]
pub enum RebuildError {
    #[error("history entry {0} does not exist")]
    UnknownRevision(i64),
    /// The project was saved without a history entry after the selected
    /// entry, for example by a migration of a build that did not record
    /// migrations in the history. States before such a save cannot be
    /// rebuilt.
    #[error(
        "there is no history entry for revision {0}, for example because a migration saved it; earlier states cannot be rebuilt"
    )]
    MissingEntry(i64),
    /// The selected entry is before a migration. Its state is in the format
    /// and domain versions before the migration and cannot be rebuilt with
    /// the current ones; the backup taken before the migration holds the
    /// state before it. `migration` is the last migration entry.
    #[error(
        "history entry {revision} is before the migration in history entry {migration}; states before a migration cannot be rebuilt, and the backup taken before the migration holds the earlier state"
    )]
    MigrationBoundary { revision: i64, migration: i64 },
    /// The current project does not have the state its last history entry
    /// records.
    #[error("the current project does not match history entry {0}")]
    CurrentMismatch(i64),
    /// The previous versions of an entry cannot be undone.
    #[error("history entry {revision} cannot be undone: {error}")]
    InvalidEntry {
        revision: i64,
        #[source]
        error: StateError,
    },
    /// The rebuilt state after an entry does not match its digest.
    #[error("the rebuilt state of history entry {0} does not match its digest")]
    DigestMismatch(i64),
    /// The rebuilt state does not pass the loading checks.
    #[error("the rebuilt state of history entry {revision} is not a valid project: {error}")]
    Invalid {
        revision: i64,
        #[source]
        error: LoadError,
    },
}

/// The verified state of the project after a history entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebuiltState {
    pub revision: i64,
    /// The provenance record of the entry's change.
    pub provenance: ProvenanceId,
    /// The canonical state, with an empty provenance list: the form of
    /// [`Project::to_state_json`] and the target that [`Project::restore`]
    /// takes.
    pub state: String,
    /// The SHA-256 digest of `state`, equal to the entry's.
    pub state_digest: Digest,
}

impl OpenProject {
    /// Rebuilds and verifies the state of the project after history entry
    /// `revision`. Reads the stored revision and the history in one read
    /// transaction; if another connection saved the project since it was
    /// opened, the error is [`StoreError::Conflict`]. Changes nothing.
    pub fn rebuild_state(&self, revision: i64) -> Result<RebuiltState, StoreError> {
        let entries = self.current_history()?;
        Ok(self.rebuild_from(&entries, revision)?)
    }

    /// The history, read in one read transaction that also checks that the
    /// stored revision is still the revision of the open project.
    pub(crate) fn current_history(&self) -> Result<Vec<HistoryEntry>, StoreError> {
        // A deferred transaction reads one consistent snapshot.
        let snapshot = self.connection.unchecked_transaction()?;
        let stored: i64 =
            snapshot.query_row("SELECT revision FROM project_ir WHERE id = 1", [], |r| {
                r.get(0)
            })?;
        if stored != self.revision {
            return Err(StoreError::Conflict);
        }
        self.history()
    }

    /// Rebuilds the state after entry `revision` from `entries`, the
    /// complete history read by [`OpenProject::current_history`].
    pub(crate) fn rebuild_from(
        &self,
        entries: &[HistoryEntry],
        revision: i64,
    ) -> Result<RebuiltState, RebuildError> {
        rebuild(
            &self.project,
            self.revision,
            entries,
            revision,
            &self.registry,
        )
    }
}

fn rebuild(
    current: &Project,
    current_revision: i64,
    entries: &[HistoryEntry],
    revision: i64,
    registry: &DomainRegistry,
) -> Result<RebuiltState, RebuildError> {
    let start = entries
        .iter()
        .position(|e| e.revision == revision)
        .ok_or(RebuildError::UnknownRevision(revision))?;
    // A migration entry is never undone, so no later entry may be one.
    if let Some(migration) = last_migration(current, &entries[start + 1..]) {
        return Err(RebuildError::MigrationBoundary {
            revision,
            migration: entries[start + 1 + migration].revision,
        });
    }
    // Every save from the selected entry to the current state has an entry.
    let chain = &entries[start..];
    for (expected, entry) in (revision..).zip(chain) {
        if entry.revision != expected {
            return Err(RebuildError::MissingEntry(expected));
        }
    }
    let last = chain.last().expect("the chain contains the selected entry");
    if last.revision != current_revision {
        return Err(RebuildError::MissingEntry(last.revision + 1));
    }

    let mut state = current.to_state_json();
    if digest_bytes(state.as_bytes()).0 != last.state_digest {
        return Err(RebuildError::CurrentMismatch(last.revision));
    }
    // Undo the later entries, newest first; after undoing an entry, the
    // state must be the one recorded by the entry before it.
    for pair in chain.windows(2).rev() {
        let (before, undone) = (&pair[0], &pair[1]);
        state = Project::state_before(state.as_bytes(), undone.previous.as_bytes(), registry)
            .map_err(|error| RebuildError::InvalidEntry {
                revision: undone.revision,
                error,
            })?;
        if digest_bytes(state.as_bytes()).0 != before.state_digest {
            return Err(RebuildError::DigestMismatch(before.revision));
        }
    }
    current
        .check_state(state.as_bytes(), registry)
        .map_err(|error| RebuildError::Invalid { revision, error })?;
    let target = &chain[0];
    Ok(RebuiltState {
        revision,
        provenance: target.provenance,
        state,
        state_digest: target.state_digest.clone(),
    })
}

/// The position in `entries` of the last entry that records a migration.
/// Only [`Project::migrate`] creates provenance records with a migration
/// activity, and provenance records are never removed, so `current` holds
/// the record of every migration entry.
pub(crate) fn last_migration(current: &Project, entries: &[HistoryEntry]) -> Option<usize> {
    entries.iter().rposition(|entry| {
        current.document().provenance.iter().any(|record| {
            record.id == entry.provenance && matches!(record.activity, Activity::Migration { .. })
        })
    })
}
