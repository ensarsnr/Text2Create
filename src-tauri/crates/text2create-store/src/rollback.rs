//! Planning and running a rollback to an earlier state (ADR-0018). A plan
//! lists what a rollback would change in the Project IR and in the artifact
//! files, and what blocks it. Planning only reads. A rollback runs only with
//! a plan the user approved, and only if the project still matches it.
//! Restoring artifact files is a later step of #14: until then, a rollback
//! that would change a file is refused.

use crate::artifacts::inspect_path;
use crate::rebuild::{RebuiltState, last_migration};
use crate::{HistoryEntry, OpenProject, StoreError};
use std::collections::BTreeMap;
use text2create_ir::ids::ArtifactId;
use text2create_ir::ids::ProvenanceId;
use text2create_ir::model::{Artifact, Ownership};
use text2create_ir::scalar::{Digest, ProjectPath};
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_ir::{KeptArtifact, PreviousRevisions, RecordChanges, WriteEnv};

/// What a rollback to an earlier history entry would do, and what blocks it.
///
/// A rollback may run only if the project still matches its plan: planning
/// again must give an equal plan. The plan records the current revision and
/// state digest, the target entry and its digest, and the file found at every
/// path that the rollback would change or that it expects to be unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollbackPlan {
    /// The revision of the project when it was planned.
    pub current_revision: i64,
    /// The digest of the current state, equal to that of its history entry.
    pub current_digest: Digest,
    /// The verified state after the selected entry.
    pub target: RebuiltState,
    /// The records the rollback changes, removes, or brings back. Empty if
    /// the final project is blocked ([`RollbackBlocker::Project`]).
    pub records: RecordChanges,
    /// The `user`-owned artifacts, which keep their records, recorded
    /// content, and files.
    pub kept: Vec<KeptArtifact>,
    /// The files of artifacts that are not `user`-owned, by path. Empty if
    /// the final project is blocked.
    pub files: Vec<FilePlan>,
    /// Actions with effects outside the project that the rollback does not
    /// undo.
    pub irreversible_actions: IrreversibleActions,
    /// Why the rollback cannot run. A plan with blockers cannot be approved.
    pub blockers: Vec<RollbackBlocker>,
}

/// The irreversible actions after the target entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrreversibleActions {
    /// Task runs are not recorded in the history yet, so it is not known
    /// whether actions with effects outside the project, such as flashing a
    /// device, happened after the target entry. A rollback would not undo
    /// them.
    NotRecorded,
}

/// What a rollback does with the file at one artifact path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePlan {
    /// The artifact of the final project at this path, or else the current
    /// one.
    pub artifact: ArtifactId,
    pub path: ProjectPath,
    pub action: FileAction,
    /// The file found when planning.
    pub found: FoundFile,
}

/// A change to an artifact file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileAction {
    /// The recorded content does not change; the file is not touched.
    Unchanged,
    /// A file with the retained content `content` is created.
    Create { content: Digest },
    /// The file, which has the recorded content `recorded`, gets the
    /// retained content `content`.
    Replace { recorded: Digest, content: Digest },
    /// The file, which has the recorded content `recorded`, is removed. Its
    /// content stays retained.
    Remove { recorded: Digest },
}

/// A file at an artifact path as found when planning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FoundFile {
    Absent,
    File {
        digest: Digest,
        size_bytes: u64,
    },
    /// The file could not be checked, for example because its path contains
    /// a symbolic link.
    Unreadable(String),
}

/// Why a rollback cannot run. Paths in messages are relative to the
/// project's `files/` directory.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RollbackBlocker {
    /// The final project cannot be built or fails the loading checks, for
    /// example because a kept `user`-owned artifact conflicts with the
    /// target state.
    #[error("{0}")]
    Project(String),
    /// A file the rollback changes does not have its recorded content.
    #[error("`{}` was changed outside Text2Create", .path.as_str())]
    ExternallyModified {
        path: ProjectPath,
        recorded: Digest,
        found: Digest,
    },
    /// A file the rollback changes is recorded but does not exist.
    #[error("`{}` is missing", .path.as_str())]
    Missing { path: ProjectPath, recorded: Digest },
    /// A file exists where the rollback creates one, without recorded
    /// content.
    #[error("`{}` exists but was not recorded", .path.as_str())]
    Unrecorded { path: ProjectPath, found: Digest },
    /// A file the rollback changes could not be checked.
    #[error("`{}` could not be checked: {reason}", .path.as_str())]
    Unreadable { path: ProjectPath, reason: String },
    /// Content the rollback writes is not retained, for example because it
    /// was recorded before content was retained or is larger than
    /// [`crate::MAX_RETAINED_CONTENT`].
    #[error("the earlier content of `{}` was not kept", .path.as_str())]
    ContentNotRetained { path: ProjectPath, content: Digest },
    /// Content the rollback writes is retained, but damaged.
    #[error("the earlier content of `{}` is damaged: {reason}", .path.as_str())]
    ContentDamaged {
        path: ProjectPath,
        content: Digest,
        reason: String,
    },
}

impl OpenProject {
    /// Plans a rollback to the state after history entry `revision` without
    /// changing anything. The target state is rebuilt and verified with
    /// [`OpenProject::rebuild_state`], whose errors are returned; what the
    /// rollback would do is computed with the rules of `Project::restore`.
    /// Everything that blocks the rollback is listed in the plan.
    pub fn plan_rollback(&self, revision: i64) -> Result<RollbackPlan, StoreError> {
        let entries = self.current_history()?;
        self.plan_from(&entries, revision)
    }

    /// Plans a rollback from `entries`, the complete history read by
    /// [`OpenProject::current_history`].
    fn plan_from(
        &self,
        entries: &[HistoryEntry],
        revision: i64,
    ) -> Result<RollbackPlan, StoreError> {
        let target = self.rebuild_from(entries, revision)?;
        let current_digest = entries
            .last()
            .expect("a rebuilt state has entries")
            .state_digest
            .clone();
        // Entries before the last migration record previous versions in the
        // format and domain versions of their time. They are not read: every
        // record of a state after the migration already has a revision at
        // least as high as any it had before it.
        let previous = self.previous_revisions(entries)?;
        let mut plan = RollbackPlan {
            current_revision: self.revision,
            current_digest,
            records: RecordChanges::default(),
            kept: Vec::new(),
            files: Vec::new(),
            irreversible_actions: IrreversibleActions::NotRecorded,
            blockers: Vec::new(),
            target,
        };
        let preview = match self.project.preview_restore(
            plan.target.provenance,
            plan.target.state.as_bytes(),
            &previous,
            &self.registry,
        ) {
            Ok(preview) => preview,
            Err(error) => {
                plan.blockers
                    .push(RollbackBlocker::Project(error.to_string()));
                return Ok(plan);
            }
        };
        plan.records = preview.changes;
        plan.kept = preview.kept;
        let current = &self.project.document().artifacts;
        let last = &preview.project.document().artifacts;
        for (now, then) in by_path(current, last).into_values() {
            let file = self.plan_file(now, then, &mut plan.blockers)?;
            plan.files.push(file);
        }
        Ok(plan)
    }

    /// Runs the rollback that the user approved as `approved`, a plan from
    /// [`OpenProject::plan_rollback`] (ADR-0011, ADR-0018).
    ///
    /// The rollback is planned again first, and runs only if the new plan is
    /// equal to the approved one; otherwise it fails with
    /// [`StoreError::RollbackOutdated`]. A plan with blockers fails with
    /// [`StoreError::RollbackBlocked`], and a plan that changes artifact
    /// files with [`StoreError::RollbackChangesFiles`], because files cannot
    /// be restored yet.
    ///
    /// The Project IR is restored with `Project::restore`, as the user, with
    /// a new provenance record that names the target state. The result is
    /// saved with a new history entry, which has no change set, in one
    /// transaction, so the rollback can itself be rolled back. On error,
    /// the open project, the database, and the files are unchanged. Returns
    /// the provenance record of the rollback.
    pub fn rollback(
        &mut self,
        approved: &RollbackPlan,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<ProvenanceId, StoreError> {
        let entries = self.current_history()?;
        let plan = self.plan_from(&entries, approved.target.revision)?;
        if plan != *approved {
            return Err(StoreError::RollbackOutdated);
        }
        if !plan.blockers.is_empty() {
            return Err(StoreError::RollbackBlocked(plan.blockers));
        }
        if plan.files.iter().any(|f| f.action != FileAction::Unchanged) {
            return Err(StoreError::RollbackChangesFiles);
        }
        let previous = self.previous_revisions(&entries)?;
        let mut next = self.project.clone();
        let provenance = next
            .restore(
                &Source::user_restore(plan.target.provenance),
                plan.target.state.as_bytes(),
                &previous,
                &mut WriteEnv {
                    registry: &self.registry,
                    clock,
                    ids,
                },
            )
            .map_err(StoreError::Restore)?;
        self.commit(next, None, provenance, None)?;
        Ok(provenance)
    }

    /// The highest earlier revisions of records, from the previous versions
    /// in `entries` since the last migration. Entries before it record
    /// previous versions in the format and domain versions of their time.
    /// They are not read: every record of a state after the migration
    /// already has a revision at least as high as any it had before it.
    fn previous_revisions(
        &self,
        entries: &[HistoryEntry],
    ) -> Result<PreviousRevisions, StoreError> {
        let since = last_migration(&self.project, entries).unwrap_or(0);
        let mut previous = PreviousRevisions::new();
        for entry in &entries[since..] {
            previous
                .record_previous_versions(entry.previous.as_bytes())
                .map_err(|e| {
                    StoreError::Corrupt(format!(
                        "history entry {} has invalid previous versions: {e}",
                        entry.revision
                    ))
                })?;
        }
        Ok(previous)
    }

    fn plan_file(
        &self,
        now: Option<&Artifact>,
        then: Option<&Artifact>,
        blockers: &mut Vec<RollbackBlocker>,
    ) -> Result<FilePlan, StoreError> {
        let artifact = then.or(now).expect("one of them exists");
        let path = artifact.path.clone();
        let found = match inspect_path(self.directory(), path.as_str()) {
            Ok(None) => FoundFile::Absent,
            Ok(Some((digest, size_bytes))) => FoundFile::File { digest, size_bytes },
            Err(error) => FoundFile::Unreadable(error.to_string()),
        };
        let content =
            |a: Option<&Artifact>| a.and_then(|a| a.content.as_ref()).map(|c| c.digest.clone());
        let (recorded, wanted) = (content(now), content(then));
        let action = match (&recorded, &wanted) {
            _ if recorded == wanted => FileAction::Unchanged,
            (None, Some(content)) => FileAction::Create {
                content: content.clone(),
            },
            (Some(recorded), Some(content)) => FileAction::Replace {
                recorded: recorded.clone(),
                content: content.clone(),
            },
            (Some(recorded), None) => FileAction::Remove {
                recorded: recorded.clone(),
            },
            (None, None) => unreachable!("equal"),
        };
        if action != FileAction::Unchanged {
            // A file is changed only if it has its recorded content.
            match (&found, &recorded) {
                (FoundFile::Absent, None) => {}
                (FoundFile::File { digest, .. }, Some(recorded)) if digest == recorded => {}
                (FoundFile::Absent, Some(recorded)) => blockers.push(RollbackBlocker::Missing {
                    path: path.clone(),
                    recorded: recorded.clone(),
                }),
                (FoundFile::File { digest, .. }, None) => {
                    blockers.push(RollbackBlocker::Unrecorded {
                        path: path.clone(),
                        found: digest.clone(),
                    })
                }
                (FoundFile::File { digest, .. }, Some(recorded)) => {
                    blockers.push(RollbackBlocker::ExternallyModified {
                        path: path.clone(),
                        recorded: recorded.clone(),
                        found: digest.clone(),
                    })
                }
                (FoundFile::Unreadable(reason), _) => blockers.push(RollbackBlocker::Unreadable {
                    path: path.clone(),
                    reason: reason.clone(),
                }),
            }
        }
        if let FileAction::Create { content } | FileAction::Replace { content, .. } = &action {
            // The content to write must be retained and intact.
            match self.retained_content(content) {
                Ok(Some(_)) => {}
                Ok(None) => blockers.push(RollbackBlocker::ContentNotRetained {
                    path: path.clone(),
                    content: content.clone(),
                }),
                Err(StoreError::Corrupt(reason)) => {
                    blockers.push(RollbackBlocker::ContentDamaged {
                        path: path.clone(),
                        content: content.clone(),
                        reason,
                    })
                }
                Err(error) => return Err(error),
            }
        }
        Ok(FilePlan {
            artifact: artifact.id,
            path,
            action,
            found,
        })
    }
}

/// The artifacts that are not `user`-owned, now and after the rollback, by
/// path. Paths are compared ignoring letter case, as on the default macOS
/// file system, so an artifact that is removed and another that returns with
/// the same path name one file.
fn by_path<'a>(
    now: &'a [Artifact],
    then: &'a [Artifact],
) -> BTreeMap<String, (Option<&'a Artifact>, Option<&'a Artifact>)> {
    let mut paths: BTreeMap<String, (Option<&Artifact>, Option<&Artifact>)> = BTreeMap::new();
    for artifact in now.iter().filter(|a| a.ownership != Ownership::User) {
        paths
            .entry(artifact.path.as_str().to_lowercase())
            .or_default()
            .0 = Some(artifact);
    }
    for artifact in then.iter().filter(|a| a.ownership != Ownership::User) {
        paths
            .entry(artifact.path.as_str().to_lowercase())
            .or_default()
            .1 = Some(artifact);
    }
    paths
}
