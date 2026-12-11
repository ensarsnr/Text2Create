//! Planning, running, and recovering a rollback to an earlier state
//! (ADR-0018). A plan lists what a rollback would change in the Project IR
//! and in the artifact files, and what blocks it. Planning only reads. A
//! rollback runs only with a plan the user approved, and only if the project
//! still matches it.
//!
//! **Files.** A rollback that changes artifact files first saves, in one
//! transaction, the current content of every file it replaces or removes and
//! a journal of the files it changes (`rollback_journal`). Then it changes
//! the files with the steps of [`OpenProject::write_artifact`], and finally
//! saves the restored document, its history entry, and the deletion of the
//! journal in one transaction. A replaced or removed file is moved to
//! `.staging/` and deleted only after that save. If a step fails, the files
//! are put back and the journal is deleted.
//!
//! **Interruptions.** If the process stops before the final save, or the
//! files cannot be put back, the journal remains. The document was not saved,
//! so it still records the content before the rollback. While a journal
//! exists, the project cannot be changed ([`StoreError::RollbackInterrupted`])
//! until [`OpenProject::recover_rollback`] has returned the files to their
//! recorded content. Recovery changes a file only if it has the content
//! before or after the rollback, and changes nothing if any file has neither.

use crate::artifacts::{
    FileChange, PlaceError, digest_bytes, inspect_path, place_files, read_path,
};
use crate::content::{MAX_RETAINED_CONTENT, Retain};
use crate::rebuild::{RebuiltState, last_migration};
use crate::{ArtifactError, HistoryEntry, OpenProject, StoreError, journal_exists};
use rusqlite::{TransactionBehavior, params};
use std::collections::BTreeMap;
use text2create_ir::ids::{ArtifactId, ProvenanceId};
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
    /// A file the rollback replaces or removes is larger than
    /// [`crate::MAX_RETAINED_CONTENT`], so its content cannot be kept for
    /// the recovery of an interrupted rollback.
    #[error("`{}` is too large to keep its current content ({size_bytes} bytes)", .path.as_str())]
    TooLargeToKeep { path: ProjectPath, size_bytes: u64 },
}

/// A rollback that changes artifact files and was interrupted before it was
/// saved ([`OpenProject::interrupted_rollback`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedRollback {
    /// The files the rollback changes, by path.
    pub files: Vec<InterruptedFile>,
}

/// A file of an interrupted rollback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedFile {
    pub artifact: ArtifactId,
    pub path: ProjectPath,
    /// The recorded content, which the file had before the rollback, or
    /// `None` if there was no file.
    pub before: Option<Digest>,
    /// The content the rollback gives the file, or `None` if it removes it.
    pub after: Option<Digest>,
    /// The file found now.
    pub found: FoundFile,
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
    /// [`StoreError::RollbackBlocked`].
    ///
    /// The Project IR is restored with `Project::restore`, as the user, with
    /// a new provenance record that names the target state. The files of the
    /// plan are created, replaced, or removed as described in the module
    /// documentation, and the result is saved with a new history entry,
    /// which has no change set, so the rollback can itself be rolled back.
    /// On error, the open project, the database, and the files are
    /// unchanged, unless the files could not be put back: then the rollback
    /// is interrupted ([`OpenProject::interrupted_rollback`]). Returns the
    /// provenance record of the rollback.
    pub fn rollback(
        &mut self,
        approved: &RollbackPlan,
        clock: &mut dyn Clock,
        ids: &mut dyn IdGenerator,
    ) -> Result<ProvenanceId, StoreError> {
        self.check_not_interrupted()?;
        let entries = self.current_history()?;
        let plan = self.plan_from(&entries, approved.target.revision)?;
        if plan != *approved {
            return Err(StoreError::RollbackOutdated);
        }
        if !plan.blockers.is_empty() {
            return Err(StoreError::RollbackBlocked(plan.blockers));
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
        let files = self.file_contents(&plan)?;
        if files.is_empty() {
            self.commit(next, None, provenance, None, false)?;
            return Ok(provenance);
        }

        self.begin_journal(&files)?;
        let changes: Vec<FileChange<'_>> = files
            .iter()
            .map(|file| FileChange {
                artifact: file.artifact,
                path: file.path.as_str(),
                before: file.before.as_ref(),
                after: file.after.as_ref().map(|(_, bytes)| bytes.as_slice()),
            })
            .collect();
        let placed = match place_files(&self.directory, &changes) {
            Ok(placed) => placed,
            Err(PlaceError { error, undone }) => {
                if undone {
                    // Best effort: a journal that remains is recovered
                    // without changes, since the files are unchanged.
                    let _ = self.end_journal();
                }
                return Err(error);
            }
        };
        match self.commit(next, None, provenance, None, true) {
            Ok(()) => {
                placed.finish();
                Ok(provenance)
            }
            Err(error) => {
                if placed.undo().is_ok() {
                    let _ = self.end_journal();
                }
                Err(error)
            }
        }
    }

    /// The rollback that changes artifact files and was interrupted before
    /// it was saved, if there is one, with the file found at each path.
    /// Changes nothing.
    pub fn interrupted_rollback(&self) -> Result<Option<InterruptedRollback>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT path, artifact, before, after FROM rollback_journal ORDER BY path")?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut files = Vec::new();
        for row in rows {
            let (path, artifact, before, after) = row?;
            let corrupt = || {
                StoreError::Corrupt(format!(
                    "the rollback journal entry for `{path}` is invalid"
                ))
            };
            let digest = |d: Option<String>| d.map(Digest::try_from).transpose();
            let path_value = ProjectPath::try_from(path.clone()).map_err(|_| corrupt())?;
            let found = match inspect_path(&self.directory, path_value.as_str()) {
                Ok(None) => FoundFile::Absent,
                Ok(Some((digest, size_bytes))) => FoundFile::File { digest, size_bytes },
                Err(error) => FoundFile::Unreadable(error.to_string()),
            };
            files.push(InterruptedFile {
                artifact: artifact.parse().map_err(|_| corrupt())?,
                before: digest(before).map_err(|_| corrupt())?,
                after: digest(after).map_err(|_| corrupt())?,
                path: path_value,
                found,
            });
        }
        Ok((!files.is_empty()).then_some(InterruptedRollback { files }))
    }

    /// Returns the files of an interrupted rollback to their recorded
    /// content, the content before the rollback, and deletes its journal,
    /// so the project can be changed again. A file that already has its
    /// recorded content is not touched; one that has the content the
    /// rollback gave it gets its recorded content back from the retained
    /// content. If any file has neither, or content it needs is not retained
    /// or damaged, the recovery fails with [`StoreError::RecoveryBlocked`]
    /// and changes nothing. Does nothing if no rollback was interrupted.
    pub fn recover_rollback(&mut self) -> Result<(), StoreError> {
        let Some(interrupted) = self.interrupted_rollback()? else {
            return Ok(());
        };
        let mut blockers = Vec::new();
        let mut back = Vec::new();
        for file in &interrupted.files {
            let path = file.path.clone();
            let found = match &file.found {
                FoundFile::Absent => None,
                FoundFile::File { digest, .. } => Some(digest),
                FoundFile::Unreadable(reason) => {
                    blockers.push(RollbackBlocker::Unreadable {
                        path,
                        reason: reason.clone(),
                    });
                    continue;
                }
            };
            if found == file.before.as_ref() {
                continue;
            }
            if found != file.after.as_ref() {
                blockers.push(match (found, &file.before) {
                    (None, Some(recorded)) => RollbackBlocker::Missing {
                        path,
                        recorded: recorded.clone(),
                    },
                    (Some(found), Some(recorded)) => RollbackBlocker::ExternallyModified {
                        path,
                        recorded: recorded.clone(),
                        found: found.clone(),
                    },
                    (Some(found), None) => RollbackBlocker::Unrecorded {
                        path,
                        found: found.clone(),
                    },
                    (None, None) => unreachable!("found is neither `before` nor `after`"),
                });
                continue;
            }
            let bytes = match &file.before {
                None => None,
                Some(content) => match self.retained_content(content) {
                    Ok(Some(bytes)) => Some(bytes),
                    Ok(None) => {
                        blockers.push(RollbackBlocker::ContentNotRetained {
                            path,
                            content: content.clone(),
                        });
                        continue;
                    }
                    Err(StoreError::Corrupt(reason)) => {
                        blockers.push(RollbackBlocker::ContentDamaged {
                            path,
                            content: content.clone(),
                            reason,
                        });
                        continue;
                    }
                    Err(error) => return Err(error),
                },
            };
            back.push((file, bytes));
        }
        if !blockers.is_empty() {
            return Err(StoreError::RecoveryBlocked(blockers));
        }
        let changes: Vec<FileChange<'_>> = back
            .iter()
            .map(|(file, bytes)| FileChange {
                artifact: file.artifact,
                path: file.path.as_str(),
                before: file.after.as_ref(),
                after: bytes.as_deref(),
            })
            .collect();
        let placed = place_files(&self.directory, &changes).map_err(|e| e.error)?;
        // The files have their recorded content now; if deleting the journal
        // fails, the next recovery only deletes it.
        self.end_journal()?;
        placed.finish();
        Ok(())
    }

    /// Fails with [`StoreError::RollbackInterrupted`] while the journal of
    /// an interrupted rollback exists.
    pub(crate) fn check_not_interrupted(&self) -> Result<(), StoreError> {
        if journal_exists(&self.connection)? {
            return Err(StoreError::RollbackInterrupted);
        }
        Ok(())
    }

    /// The files a rollback changes, ordered so that removals come first and
    /// creations last, with the content they get and the content they have
    /// now. Fails without changes if a file does not have its recorded
    /// content or a content is not retained.
    fn file_contents(&self, plan: &RollbackPlan) -> Result<Vec<FileContent>, StoreError> {
        let mut files = Vec::new();
        for file in &plan.files {
            let (before, after) = match &file.action {
                FileAction::Unchanged => continue,
                FileAction::Create { content } => (None, Some(content)),
                FileAction::Replace { recorded, content } => (Some(recorded), Some(content)),
                FileAction::Remove { recorded } => (Some(recorded), None),
            };
            let path = file.path.clone();
            let after = match after {
                None => None,
                Some(content) => {
                    let bytes = self.retained_content(content)?.ok_or_else(|| {
                        StoreError::RollbackBlocked(vec![RollbackBlocker::ContentNotRetained {
                            path: path.clone(),
                            content: content.clone(),
                        }])
                    })?;
                    Some((content.clone(), bytes))
                }
            };
            let current = match before {
                None => None,
                Some(recorded) => {
                    let missing = || ArtifactError::Missing {
                        path: format!("files/{}", path.as_str()),
                    };
                    let bytes = read_path(&self.directory, path.as_str(), MAX_RETAINED_CONTENT)?
                        .ok_or_else(missing)?;
                    let (found, _) = digest_bytes(&bytes);
                    if found != *recorded {
                        return Err(ArtifactError::ExternallyModified {
                            path: format!("files/{}", path.as_str()),
                            recorded: recorded.clone(),
                            found,
                        }
                        .into());
                    }
                    Some(bytes)
                }
            };
            files.push(FileContent {
                artifact: file.artifact,
                path,
                before: before.cloned(),
                after,
                current,
            });
        }
        files.sort_by_key(|f| match (&f.before, &f.after) {
            (Some(_), None) => 0,
            (Some(_), Some(_)) => 1,
            _ => 2,
        });
        Ok(files)
    }

    /// Saves the journal of a rollback and the current content of every file
    /// it replaces or removes, in one transaction, before any file changes.
    fn begin_journal(&mut self, files: &[FileContent]) -> Result<(), StoreError> {
        let retain: Vec<Retain<'_>> = files
            .iter()
            .filter_map(|f| {
                Some(Retain {
                    digest: f.before.as_ref()?,
                    size_bytes: f.current.as_ref()?.len() as u64,
                    bytes: f.current.as_ref()?,
                })
            })
            .collect();
        for content in &retain {
            content.check()?;
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: i64 =
            transaction.query_row("SELECT revision FROM project_ir WHERE id = 1", [], |r| {
                r.get(0)
            })?;
        if stored != self.revision {
            return Err(StoreError::Conflict);
        }
        if journal_exists(&transaction)? {
            return Err(StoreError::RollbackInterrupted);
        }
        for content in &retain {
            content.save(&transaction)?;
        }
        for file in files {
            transaction.execute(
                "INSERT INTO rollback_journal (path, artifact, before, after)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    file.path.as_str(),
                    file.artifact.to_string(),
                    file.before.as_ref().map(Digest::as_str),
                    file.after.as_ref().map(|(digest, _)| digest.as_str()),
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Deletes the journal of a rollback.
    fn end_journal(&mut self) -> Result<(), StoreError> {
        self.connection
            .execute("DELETE FROM rollback_journal", [])?;
        Ok(())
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
        if let (
            FileAction::Replace { .. } | FileAction::Remove { .. },
            FoundFile::File { size_bytes, .. },
        ) = (&action, &found)
        {
            // The current content is kept until the rollback is saved.
            if *size_bytes > MAX_RETAINED_CONTENT {
                blockers.push(RollbackBlocker::TooLargeToKeep {
                    path: path.clone(),
                    size_bytes: *size_bytes,
                });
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

/// A file a rollback changes.
struct FileContent {
    artifact: ArtifactId,
    path: ProjectPath,
    /// The recorded content, or `None` if there is no file.
    before: Option<Digest>,
    /// The content the file gets, with its bytes, or `None` to remove it.
    after: Option<(Digest, Vec<u8>)>,
    /// The bytes of the file now, if `before` is set.
    current: Option<Vec<u8>>,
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

#[cfg(test)]
mod tests {
    //! Interrupted rollbacks, simulated by stopping after some files were
    //! changed (`crash_hook`), as if the process had stopped there.

    use super::*;
    use crate::artifacts::crash_hook;
    use crate::{ArtifactWrite, ProjectStore, WriteMode};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use text2create_ir::change::ChangeSet;
    use text2create_ir::domain::DomainRegistry;
    use text2create_ir::scalar::{Text, Timestamp};

    struct TestClock(u32);

    impl Clock for TestClock {
        fn now(&mut self) -> Timestamp {
            self.0 += 1;
            Timestamp::try_from(format!("2026-12-11T11:00:{:02}.000Z", self.0)).unwrap()
        }
    }

    struct TestIds(u128);

    impl IdGenerator for TestIds {
        fn next_uuid(&mut self) -> uuid::Uuid {
            self.0 += 1;
            uuid::Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000 + self.0)
        }
    }

    /// A project whose generated artifact `g.txt` was written with `one`
    /// (entry 3) and then `two`, and whose generated artifact `n.txt` was
    /// written with `new` after that (entry 6). A rollback to entry 3
    /// removes `n.txt` and gives `g.txt` its earlier content.
    struct Fixture {
        root: PathBuf,
        store: ProjectStore,
        project: Option<OpenProject>,
        clock: TestClock,
        ids: TestIds,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "text2create-rollback-test-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let store = ProjectStore::new(root.clone(), Arc::new(DomainRegistry::new()));
            let (mut clock, mut ids) = (TestClock(0), TestIds(0));
            let project = store
                .create(
                    &Source::user_edit(),
                    Text::try_from("Rollback".to_owned()).unwrap(),
                    None,
                    &mut clock,
                    &mut ids,
                )
                .unwrap(); // 1
            let mut fixture = Self {
                root,
                store,
                project: Some(project),
                clock,
                ids,
            };
            let g = fixture.add("g.txt"); // 2
            fixture.write(g, b"one", WriteMode::Create).unwrap(); // 3
            let replace = WriteMode::Replace {
                expected: digest_bytes(b"one").0,
            };
            fixture.write(g, b"two", replace).unwrap(); // 4
            let n = fixture.add("n.txt"); // 5
            fixture.write(n, b"new", WriteMode::Create).unwrap(); // 6
            fixture
        }

        fn project(&mut self) -> &mut OpenProject {
            self.project.as_mut().unwrap()
        }

        fn add(&mut self, path: &str) -> ArtifactId {
            let json = format!(
                r#"{{"inputs": [], "operations": [{{"op": "add_artifact", "kind": "core.document",
                "path": "{path}", "ownership": "generated"}}]}}"#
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
            artifact: ArtifactId,
            bytes: &[u8],
            mode: WriteMode,
        ) -> Result<(), StoreError> {
            let (clock, ids) = (&mut self.clock, &mut self.ids);
            self.project
                .as_mut()
                .unwrap()
                .write_artifact(
                    &Source::user_edit(),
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

        /// Rolls back to entry 3, stopping after `crash_after` files.
        fn roll_back(&mut self, crash_after: Option<usize>) -> Result<ProvenanceId, StoreError> {
            let plan = self.project().plan_rollback(3).unwrap();
            assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
            crash_hook::set(crash_after);
            let (clock, ids) = (&mut self.clock, &mut self.ids);
            let result = self.project.as_mut().unwrap().rollback(&plan, clock, ids);
            crash_hook::set(None);
            result
        }

        fn file(&mut self, path: &str) -> Option<Vec<u8>> {
            fs::read(self.project().directory().join("files").join(path)).ok()
        }

        fn set_file(&mut self, path: &str, bytes: &[u8]) {
            fs::write(self.project().directory().join("files").join(path), bytes).unwrap();
        }

        /// Closes the project and opens it again, as after a restart.
        fn reopen(&mut self) {
            let id = self.project().id();
            self.project.take().unwrap().close().unwrap();
            self.project = Some(self.store.open(id).unwrap());
        }

        fn revision(&mut self) -> i64 {
            self.project().history().unwrap().last().unwrap().revision
        }

        /// Checks that every artifact file has its recorded content.
        fn assert_files_match_records(&mut self) {
            let checks = self.project().check_artifacts();
            for check in checks {
                assert!(
                    matches!(check.status, crate::ArtifactStatus::Unchanged),
                    "{:?}",
                    check
                );
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn digest(bytes: &[u8]) -> Digest {
        digest_bytes(bytes).0
    }

    #[track_caller]
    fn assert_interrupted(error: StoreError) {
        assert!(matches!(error, StoreError::RollbackInterrupted), "{error}");
    }

    #[test]
    fn an_interrupted_rollback_blocks_changes_until_it_is_recovered() {
        let mut f = Fixture::new("interrupted");
        // `n.txt` is removed first, then the process stops.
        let error = f.roll_back(Some(1)).unwrap_err();
        assert!(error.to_string().contains("simulated crash"), "{error}");
        assert_eq!(f.file("n.txt"), None);
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"two"[..]));
        assert_eq!(f.revision(), 6);

        // After a restart, the journal still exists.
        f.reopen();
        let interrupted = f.project().interrupted_rollback().unwrap().unwrap();
        let g = &interrupted.files[0];
        assert_eq!(g.path.as_str(), "g.txt");
        assert_eq!(
            (g.before.clone(), g.after.clone()),
            (Some(digest(b"two")), Some(digest(b"one")))
        );
        assert_eq!(
            g.found,
            FoundFile::File {
                digest: digest(b"two"),
                size_bytes: 3
            }
        );
        let n = &interrupted.files[1];
        assert_eq!(n.path.as_str(), "n.txt");
        assert_eq!(
            (n.before.clone(), n.after.clone()),
            (Some(digest(b"new")), None)
        );
        assert_eq!(n.found, FoundFile::Absent);

        // The project cannot be changed.
        let g_id = f.project().project().document().artifacts[0].id;
        let replace = WriteMode::Replace {
            expected: digest(b"two"),
        };
        assert_interrupted(f.write(g_id, b"three", replace).unwrap_err());
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"two"[..]));
        let changes = ChangeSet::from_json(
            br#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Other", "description": null}]}"#,
        )
        .unwrap();
        let (clock, ids) = (&mut f.clock, &mut f.ids);
        let error = f
            .project
            .as_mut()
            .unwrap()
            .apply(&Source::user_edit(), &changes, clock, ids)
            .unwrap_err();
        assert_interrupted(error);
        // Planning still works and reports the missing file; a rollback is
        // refused before the plan is compared.
        let plan = f.project().plan_rollback(3).unwrap();
        let (clock, ids) = (&mut f.clock, &mut f.ids);
        let error = f
            .project
            .as_mut()
            .unwrap()
            .rollback(&plan, clock, ids)
            .unwrap_err();
        assert_interrupted(error);
        assert_eq!(f.revision(), 6);

        // Recovery returns `n.txt` from the retained content.
        f.project().recover_rollback().unwrap();
        assert_eq!(f.project().interrupted_rollback().unwrap(), None);
        assert_eq!(f.file("n.txt").as_deref(), Some(&b"new"[..]));
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"two"[..]));
        f.assert_files_match_records();
        assert_eq!(f.revision(), 6);
        // Recovering again does nothing, and the rollback can run now.
        f.project().recover_rollback().unwrap();
        f.roll_back(None).unwrap();
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"one"[..]));
        assert_eq!(f.file("n.txt"), None);
        f.assert_files_match_records();
        assert_eq!(f.revision(), 7);
    }

    #[test]
    fn every_file_of_a_rollback_interrupted_after_all_changes_is_returned() {
        let mut f = Fixture::new("all-changed");
        f.roll_back(Some(2)).unwrap_err();
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"one"[..]));
        assert_eq!(f.file("n.txt"), None);
        f.reopen();
        f.project().recover_rollback().unwrap();
        assert_eq!(f.file("g.txt").as_deref(), Some(&b"two"[..]));
        assert_eq!(f.file("n.txt").as_deref(), Some(&b"new"[..]));
        f.assert_files_match_records();
        // Only the retained previous contents remain in `.staging/`, as
        // after any interrupted write; nothing in `files/` refers to them.
        assert_eq!(f.project().interrupted_rollback().unwrap(), None);
    }

    #[test]
    fn files_returned_by_the_user_need_no_changes() {
        let mut f = Fixture::new("returned-by-user");
        f.roll_back(Some(2)).unwrap_err();
        f.set_file("g.txt", b"two");
        f.set_file("n.txt", b"new");
        f.project().recover_rollback().unwrap();
        assert_eq!(f.project().interrupted_rollback().unwrap(), None);
        f.assert_files_match_records();
    }

    #[test]
    fn recovery_changes_no_file_that_has_neither_content() {
        let mut f = Fixture::new("neither");
        f.roll_back(Some(2)).unwrap_err();
        f.set_file("g.txt", b"external");
        let error = f.project().recover_rollback().unwrap_err();
        let StoreError::RecoveryBlocked(blockers) = &error else {
            panic!("{error}");
        };
        assert_eq!(
            blockers,
            &[RollbackBlocker::ExternallyModified {
                path: ProjectPath::try_from("g.txt".to_owned()).unwrap(),
                recorded: digest(b"two"),
                found: digest(b"external"),
            }]
        );
        // `n.txt` could be returned, but nothing changed.
        assert_eq!(f.file("n.txt"), None);
        assert!(f.project().interrupted_rollback().unwrap().is_some());
        // After the user returns the file, recovery completes.
        f.set_file("g.txt", b"two");
        f.project().recover_rollback().unwrap();
        f.assert_files_match_records();
    }
}
