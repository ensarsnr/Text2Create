//! Project commands: the frontend's interface to project persistence.
//!
//! The logic lives in [`ProjectService`], which has no Tauri dependency and is
//! tested directly. The commands are thin wrappers around it. All input from
//! the frontend is validated here, and the source of every change is assigned
//! in Rust: changes requested by the frontend are user edits.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use text2create_ir::KeptTarget;
use text2create_ir::change::{ChangeSet, Operation, PlanDecision, Ref, RequirementDecision};
use text2create_ir::domain::DomainRegistry;
use text2create_ir::ids::{PlanId, ProjectId, RequirementId};
use text2create_ir::model::{Activity, InputRef, Ownership, ProjectDocument, ProvenanceRecord};
use text2create_ir::scalar::{Digest, Kind, ProjectPath, Text};
use text2create_ir::source::{Clock, Source, SystemClock, UuidV7Generator};
use text2create_store::{
    ArtifactStatus, ArtifactWrite, FileAction, FoundFile, OpenProject, ProjectStore, RebuildError,
    RollbackPlan, StoreError, WriteMode,
};

/// Directory under the application data directory that holds the projects.
pub const PROJECTS_DIRECTORY: &str = "projects";

/// The open project as returned to the frontend.
#[derive(Debug, Serialize)]
pub struct ProjectView {
    pub id: String,
    pub document: ProjectDocument,
    /// The state of every artifact file, checked when the project is opened
    /// and after a rollback or its recovery. `None` for results of other
    /// operations, which do not check files.
    pub artifacts: Option<Vec<ArtifactCheckView>>,
    /// The files of a rollback that was interrupted before it was saved.
    /// While it is set, the project cannot be changed until the files are
    /// returned to their recorded content (`recover_project_rollback`).
    pub interrupted_rollback: Option<Vec<InterruptedFileView>>,
}

/// A file of an interrupted rollback.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct InterruptedFileView {
    pub path: String,
    /// The recorded content, or `None` if there was no file.
    pub before: Option<String>,
    /// The content the rollback gave it, or `None` if it removed it.
    pub after: Option<String>,
    /// `before`, `after`, `other` (neither; recovery will refuse), or
    /// `unreadable`.
    pub found: &'static str,
}

/// One entry of the project history, newest first in [`HistoryView`].
#[derive(Debug, Serialize)]
pub struct HistoryEntryView {
    pub revision: i64,
    /// The provenance record of the change: its time, actor, and activity.
    pub provenance: ProvenanceRecord,
    /// The operations of the change set; empty for the creation, a
    /// migration, and a rollback.
    pub operations: Vec<Operation>,
    /// Why the project cannot be rolled back to this entry, or `None` if a
    /// rollback can be planned.
    pub not_restorable: Option<&'static str>,
}

/// The project history.
#[derive(Debug, Serialize)]
pub struct HistoryView {
    pub entries: Vec<HistoryEntryView>,
}

/// A rollback plan for the user to approve (ADR-0011, ADR-0018).
#[derive(Debug, Serialize)]
pub struct RollbackPlanView {
    pub target_revision: i64,
    pub current_revision: i64,
    /// `format`, `domains`, or `project`, if they change.
    pub parts: Vec<String>,
    /// Identifiers of the records that change, are removed, or return.
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    pub returning: Vec<String>,
    /// The `user`-owned artifacts, which are kept as they are.
    pub kept: Vec<KeptArtifactView>,
    /// The artifact files that change.
    pub files: Vec<FilePlanView>,
    /// Task runs are not recorded yet, so actions with effects outside the
    /// project are unknown; a rollback never undoes them.
    pub irreversible_actions: &'static str,
    /// Why the rollback cannot run. A plan with blockers cannot be approved.
    pub blockers: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct KeptArtifactView {
    pub artifact: String,
    /// `absent` (the target state does not contain it), `different`, or
    /// `same`.
    pub target: &'static str,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct FilePlanView {
    pub artifact: String,
    pub path: String,
    /// `create`, `replace`, or `remove`.
    pub action: &'static str,
}

/// The state of an artifact file compared with its recorded content. A
/// difference is only reported; nothing is recorded or repaired.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ArtifactCheckView {
    pub artifact: String,
    pub path: String,
    /// `unchanged`, `not_produced`, `missing`, `changed` (outside
    /// Text2Create), `unrecorded` (a file exists without recorded content), or
    /// `unreadable`.
    pub status: &'static str,
    /// The digest of the file as found, for `changed` and `unrecorded`.
    pub digest: Option<String>,
    /// Why the file could not be checked, for `unreadable`.
    pub error: Option<String>,
}

fn artifact_checks(project: &OpenProject) -> Vec<ArtifactCheckView> {
    project
        .check_artifacts()
        .into_iter()
        .map(|check| {
            let (status, digest, error) = match check.status {
                ArtifactStatus::Unchanged => ("unchanged", None, None),
                ArtifactStatus::NotProduced => ("not_produced", None, None),
                ArtifactStatus::Missing => ("missing", None, None),
                ArtifactStatus::Changed { digest, .. } => ("changed", Some(digest), None),
                ArtifactStatus::Unrecorded { digest, .. } => ("unrecorded", Some(digest), None),
                ArtifactStatus::Unreadable(error) => ("unreadable", None, Some(error.to_string())),
            };
            ArtifactCheckView {
                artifact: check.artifact.to_string(),
                path: check.path.as_str().to_owned(),
                status,
                digest: digest.map(|d| d.as_str().to_owned()),
                error,
            }
        })
        .collect()
}

/// An entry of the project list.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct ProjectListEntry {
    pub id: String,
    pub name: String,
    pub updated_at: String,
}

/// The project list returned to the frontend.
#[derive(Debug, Serialize)]
pub struct ProjectListView {
    pub projects: Vec<ProjectListEntry>,
    /// Project directories that could not be read, with the reason.
    pub unreadable: Vec<String>,
}

/// Creates, lists, opens, changes, and closes projects. At most one project
/// is open at a time.
pub struct ProjectService {
    store: ProjectStore,
    pub(crate) current: Option<OpenProject>,
    /// The rollback plan last shown to the user, which `roll_back` runs.
    /// Cleared by every other operation.
    pending: Option<RollbackPlan>,
    pub(crate) clock: SystemClock,
    pub(crate) ids: UuidV7Generator,
}

fn view(project: &OpenProject) -> Result<ProjectView, String> {
    Ok(ProjectView {
        id: project.id().to_string(),
        document: project.project().document().clone(),
        artifacts: None,
        interrupted_rollback: interrupted_files(project)?,
    })
}

/// A view that also checks every artifact file.
fn checked_view(project: &OpenProject) -> Result<ProjectView, String> {
    let mut result = view(project)?;
    result.artifacts = Some(artifact_checks(project));
    Ok(result)
}

fn interrupted_files(project: &OpenProject) -> Result<Option<Vec<InterruptedFileView>>, String> {
    let Some(interrupted) = project.interrupted_rollback().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let digest = |d: &Option<Digest>| d.as_ref().map(|d| d.as_str().to_owned());
    let files = interrupted
        .files
        .iter()
        .map(|file| {
            let found = match &file.found {
                FoundFile::Unreadable(_) => "unreadable",
                found => {
                    let found = match found {
                        FoundFile::File { digest, .. } => Some(digest),
                        _ => None,
                    };
                    if found == file.before.as_ref() {
                        "before"
                    } else if found == file.after.as_ref() {
                        "after"
                    } else {
                        "other"
                    }
                }
            };
            InterruptedFileView {
                path: file.path.as_str().to_owned(),
                before: digest(&file.before),
                after: digest(&file.after),
                found,
            }
        })
        .collect();
    Ok(Some(files))
}

fn plan_view(plan: &RollbackPlan) -> RollbackPlanView {
    RollbackPlanView {
        target_revision: plan.target.revision,
        current_revision: plan.current_revision,
        parts: plan.records.parts.clone(),
        changed: plan.records.changed.clone(),
        removed: plan.records.removed.clone(),
        returning: plan.records.returning.clone(),
        kept: plan
            .kept
            .iter()
            .map(|kept| KeptArtifactView {
                artifact: kept.artifact.to_string(),
                target: match kept.target {
                    KeptTarget::Absent => "absent",
                    KeptTarget::Different => "different",
                    KeptTarget::Same => "same",
                },
            })
            .collect(),
        files: plan
            .files
            .iter()
            .filter_map(|file| {
                let action = match file.action {
                    FileAction::Unchanged => return None,
                    FileAction::Create { .. } => "create",
                    FileAction::Replace { .. } => "replace",
                    FileAction::Remove { .. } => "remove",
                };
                Some(FilePlanView {
                    artifact: file.artifact.to_string(),
                    path: file.path.as_str().to_owned(),
                    action,
                })
            })
            .collect(),
        irreversible_actions: "not_recorded",
        blockers: plan.blockers.iter().map(ToString::to_string).collect(),
    }
}

impl ProjectService {
    /// A service for the projects under `root`, with the domains of this
    /// build (ADR-0029).
    pub fn new(root: PathBuf) -> Self {
        Self::with_registry(root, text2create_domains::registry())
    }

    fn with_registry(root: PathBuf, registry: DomainRegistry) -> Self {
        Self {
            store: ProjectStore::new(root, Arc::new(registry)),
            current: None,
            pending: None,
            clock: SystemClock,
            ids: UuidV7Generator,
        }
    }

    /// Creates a project and opens it. The previously open project is closed.
    pub fn create(&mut self, name: &str, description: Option<&str>) -> Result<ProjectView, String> {
        let name = Text::try_from(name.to_owned()).map_err(|e| format!("Project name: {e}"))?;
        let description = description
            .map(|d| Text::try_from(d.to_owned()))
            .transpose()
            .map_err(|e| format!("Project description: {e}"))?;
        self.close()?;
        let project = self
            .store
            .create(
                &Source::user_edit(),
                name,
                description,
                &mut self.clock,
                &mut self.ids,
            )
            .map_err(|e| e.to_string())?;
        let result = view(&project)?;
        self.current = Some(project);
        Ok(result)
    }

    pub fn list(&self) -> Result<ProjectListView, String> {
        let list = self.store.list().map_err(|e| e.to_string())?;
        Ok(ProjectListView {
            projects: list
                .projects
                .into_iter()
                .map(|p| ProjectListEntry {
                    id: p.id.to_string(),
                    name: p.name.as_str().to_owned(),
                    updated_at: p.updated_at.as_str().to_owned(),
                })
                .collect(),
            unreadable: list
                .unreadable
                .into_iter()
                .map(|u| {
                    let directory = u.directory.file_name().map_or_else(
                        || u.directory.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    format!("{directory}: {}", u.error)
                })
                .collect(),
        })
    }

    /// Opens a project. The previously open project is closed first. Every
    /// artifact file is compared with its recorded content, so that changes
    /// made outside Text2Create are reported (#13).
    ///
    /// A project written with an older format or domain version is not
    /// opened and not changed. Migrating it changes the stored project
    /// permanently, so it requires the user's explicit approval (ADR-0011).
    /// The approval flow does not exist yet (#26), so the application never
    /// migrates; the error describes the migration that would be needed.
    pub fn open(&mut self, id: &str) -> Result<ProjectView, String> {
        let id: ProjectId = id.parse().map_err(|e| format!("Project: {e}"))?;
        self.close()?;
        let mut project = match self.store.open(id) {
            Ok(project) => project,
            Err(StoreError::NeedsMigration(_)) => return Err(self.migration_required(id)),
            Err(error) => return Err(error.to_string()),
        };
        // A task run is running in the database only while this application
        // runs it, so one found now was interrupted (ADR-0035).
        let now = self.clock.now();
        project
            .recover_interrupted_runs(&now)
            .map_err(|e| e.to_string())?;
        let result = checked_view(&project)?;
        self.current = Some(project);
        Ok(result)
    }

    /// The message for a project that needs a migration that cannot be
    /// approved yet. Planning reads the project without changing it.
    fn migration_required(&self, id: ProjectId) -> String {
        let steps = match self.store.plan_migration(id) {
            Ok(plan) => plan
                .steps
                .iter()
                .map(|step| match &step.domain {
                    None => format!("format {} to {}", step.from, step.to),
                    Some(domain) => {
                        format!("domain `{}` {} to {}", domain.as_str(), step.from, step.to)
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
            Err(error) => return error.to_string(),
        };
        format!(
            "This project was saved by an older version of Text2Create and must be migrated \
             ({steps}) before it can be opened. A migration needs your approval, which this \
             version cannot ask for yet. The project was not changed."
        )
    }

    /// Applies a change set to the open project as a user edit and saves it.
    ///
    /// The change set is passed as a JSON string and parsed with the strict
    /// parser, because Tauri would otherwise parse it into a JSON value that
    /// silently drops repeated keys.
    pub fn apply_user_changes(&mut self, changes: &str) -> Result<ProjectView, String> {
        let changes = ChangeSet::from_json(changes.as_bytes()).map_err(|e| e.to_string())?;
        self.pending = None;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        project
            .apply(
                &Source::user_edit(),
                &changes,
                &mut self.clock,
                &mut self.ids,
            )
            .map_err(|e| e.to_string())?;
        view(project)
    }

    /// Checks that the project `id` is open and can be changed, before an AI
    /// request whose result is applied to it is sent.
    pub fn check_changeable(&self, id: &str) -> Result<(), String> {
        let project = self.open_project(id)?;
        if project
            .interrupted_rollback()
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Err(
                "The project cannot be changed until its interrupted rollback is \
                        recovered."
                    .to_owned(),
            );
        }
        Ok(())
    }

    /// Confirms or rejects the requirement `requirement` of the open project
    /// `id`, as a user edit. `rev` is the revision the user saw; the decision
    /// is refused if the requirement changed since.
    pub fn decide_requirement(
        &mut self,
        id: &str,
        requirement: &str,
        rev: u32,
        decision: RequirementDecision,
    ) -> Result<ProjectView, String> {
        self.check_changeable(id)?;
        let requirement: RequirementId = requirement
            .parse()
            .map_err(|_| "The requirement is not valid.".to_owned())?;
        let found = self
            .open_project(id)?
            .project()
            .document()
            .requirements
            .iter()
            .find(|r| r.id == requirement)
            .ok_or("The requirement was not found.")?;
        if found.provenance.rev != rev {
            return Err("The requirement changed after it was shown. Review it again.".to_owned());
        }
        self.apply_user_operation(Operation::DecideRequirement {
            requirement: Ref::Id(requirement),
            decision,
        })
    }

    /// Approves or archives the plan `plan` of the open project `id`, as a
    /// user edit. `rev` is the revision the user saw; the decision is refused
    /// if the plan changed since. A plan is approved only if every active
    /// task passes the check of the built-in tool registry (ADR-0028).
    pub fn decide_plan(
        &mut self,
        id: &str,
        plan: &str,
        rev: u32,
        decision: PlanDecision,
    ) -> Result<ProjectView, String> {
        self.check_changeable(id)?;
        let plan: PlanId = plan
            .parse()
            .map_err(|_| "The plan is not valid.".to_owned())?;
        let found = self
            .open_project(id)?
            .project()
            .document()
            .plans
            .iter()
            .find(|p| p.id == plan)
            .ok_or("The plan was not found.")?;
        if found.provenance.rev != rev {
            return Err("The plan changed after it was shown. Review it again.".to_owned());
        }
        if decision == PlanDecision::Approve
            && let Err(problems) = text2create_tools::builtin::registry().check_plan(found)
        {
            let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
            return Err(format!(
                "The plan cannot be approved: {}.",
                problems.join("; ")
            ));
        }
        self.apply_user_operation(Operation::DecidePlan {
            plan: Ref::Id(plan),
            decision,
        })
    }

    /// Applies one operation to the open project as a user edit and saves it.
    fn apply_user_operation(&mut self, operation: Operation) -> Result<ProjectView, String> {
        self.pending = None;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        project
            .apply(
                &Source::user_edit(),
                &ChangeSet::new(vec![operation]),
                &mut self.clock,
                &mut self.ids,
            )
            .map_err(|e| e.to_string())?;
        view(project)
    }

    /// The project `id`, which must be open.
    pub fn current(&self, id: &str) -> Result<ProjectView, String> {
        view(self.open_project(id)?)
    }

    /// Applies a model's interpretation of the user's input to the project
    /// `id`, which must still be open, and saves it. The change set comes from
    /// validated model output; the source records the model.
    pub fn apply_interpretation(
        &mut self,
        id: &str,
        source: &Source,
        changes: &ChangeSet,
    ) -> Result<ProjectView, String> {
        self.open_project(id)?;
        self.pending = None;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        project
            .apply(source, changes, &mut self.clock, &mut self.ids)
            .map_err(|e| e.to_string())?;
        view(project)
    }

    /// Writes `bytes` as the content of the artifact of kind `kind` at
    /// `path` of the project `id`, which must still be open and changeable,
    /// with `source` as its producer and `inputs` as what it was derived
    /// from. The artifact is added first if the project has none at `path`;
    /// recorded content is replaced. Used by steps of the application,
    /// whose content comes from validated model output.
    pub(crate) fn write_generated_file(
        &mut self,
        id: &str,
        source: &Source,
        kind: Kind,
        path: &ProjectPath,
        bytes: &[u8],
        inputs: Vec<InputRef>,
    ) -> Result<(), String> {
        self.check_changeable(id)?;
        self.pending = None;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        let find = |project: &OpenProject| {
            project
                .project()
                .document()
                .artifacts
                .iter()
                .find(|a| &a.path == path)
                .cloned()
        };
        let artifact = match find(project) {
            Some(artifact) => artifact,
            None => {
                let changes = ChangeSet {
                    inputs: inputs.clone(),
                    operations: vec![Operation::AddArtifact {
                        temp: None,
                        kind,
                        path: path.clone(),
                        ownership: Ownership::Generated,
                    }],
                };
                project
                    .apply(source, &changes, &mut self.clock, &mut self.ids)
                    .map_err(|e| e.to_string())?;
                find(project).ok_or("The file was not added to the project.")?
            }
        };
        let mode = match &artifact.content {
            Some(content) => WriteMode::Replace {
                expected: content.digest.clone(),
            },
            None => WriteMode::Create,
        };
        project
            .write_artifact(
                source,
                ArtifactWrite {
                    artifact: artifact.id,
                    bytes,
                    mode,
                    inputs,
                },
                &mut self.clock,
                &mut self.ids,
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The open project, if it is `id`.
    pub(crate) fn open_project(&self, id: &str) -> Result<&OpenProject, String> {
        match &self.current {
            Some(project) if project.id().to_string() == id => Ok(project),
            Some(_) => Err("Another project is open now. Nothing was changed.".to_owned()),
            None => Err("No project is open.".to_owned()),
        }
    }

    /// The history of the open project, newest entry first. Entries that
    /// cannot be rolled back to are marked with the reason.
    pub fn history(&self) -> Result<HistoryView, String> {
        let project = self.current.as_ref().ok_or("No project is open.")?;
        let entries = project.history().map_err(|e| e.to_string())?;
        let records = &project.project().document().provenance;
        let record = |entry: &text2create_store::HistoryEntry| {
            records.iter().find(|r| r.id == entry.provenance).cloned()
        };
        // States before the last migration cannot be rebuilt (ADR-0018).
        let last_migration = entries.iter().rposition(|entry| {
            matches!(
                record(entry).map(|r| r.activity),
                Some(Activity::Migration { .. })
            )
        });
        let mut views = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let provenance = record(entry).ok_or_else(|| {
                format!(
                    "The history entry {} names a provenance record the project does not have.",
                    entry.revision
                )
            })?;
            let not_restorable = if index + 1 == entries.len() {
                Some("current")
            } else if last_migration.is_some_and(|m| index < m) {
                Some("before_migration")
            } else {
                None
            };
            views.push(HistoryEntryView {
                revision: entry.revision,
                provenance,
                operations: entry
                    .changes
                    .as_ref()
                    .map(|c| c.operations.clone())
                    .unwrap_or_default(),
                not_restorable,
            });
        }
        views.reverse();
        Ok(HistoryView { entries: views })
    }

    /// Plans a rollback of the open project to the state after history
    /// entry `revision` without changing anything, and keeps the plan for
    /// [`ProjectService::roll_back`].
    pub fn plan_rollback(&mut self, revision: i64) -> Result<RollbackPlanView, String> {
        self.pending = None;
        let project = self.current.as_ref().ok_or("No project is open.")?;
        let plan = project.plan_rollback(revision).map_err(|e| match e {
            StoreError::Rebuild(RebuildError::MigrationBoundary { .. }) => {
                "This state was saved before the project was migrated and cannot be restored."
                    .to_owned()
            }
            e => e.to_string(),
        })?;
        let result = plan_view(&plan);
        if plan.blockers.is_empty() {
            self.pending = Some(plan);
        }
        Ok(result)
    }

    /// Runs the rollback that the user approved: the plan last returned by
    /// [`ProjectService::plan_rollback`], which must be for the same target
    /// and current revision. The store runs it only if the project still
    /// matches the plan. Every artifact file is checked afterwards.
    pub fn roll_back(
        &mut self,
        target_revision: i64,
        current_revision: i64,
    ) -> Result<ProjectView, String> {
        let plan = self
            .pending
            .take()
            .filter(|p| {
                p.target.revision == target_revision && p.current_revision == current_revision
            })
            .ok_or("This rollback was not reviewed. Review it again before you approve it.")?;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        match project.rollback(&plan, &mut self.clock, &mut self.ids) {
            Ok(_) => checked_view(project),
            Err(StoreError::RollbackOutdated) => Err(
                "The project or one of its files changed after you reviewed the rollback. Review it again."
                    .to_owned(),
            ),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Forgets the rollback plan the user reviewed, so it can no longer be
    /// approved. Nothing else changes.
    pub fn cancel_rollback(&mut self) {
        self.pending = None;
    }

    /// Returns the files of an interrupted rollback to their recorded
    /// content, so the project can be changed again.
    pub fn recover_rollback(&mut self) -> Result<ProjectView, String> {
        self.pending = None;
        let project = self.current.as_mut().ok_or("No project is open.")?;
        project.recover_rollback().map_err(|e| e.to_string())?;
        checked_view(project)
    }

    /// Closes the open project, if any.
    pub fn close(&mut self) -> Result<(), String> {
        self.pending = None;
        match self.current.take() {
            Some(project) => project.close().map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }
}

/// The managed state of the project commands.
pub type ProjectState = Mutex<ProjectService>;

pub(crate) fn lock(
    state: &ProjectState,
) -> Result<std::sync::MutexGuard<'_, ProjectService>, String> {
    state
        .lock()
        .map_err(|_| "The project service is unavailable.".to_owned())
}

#[tauri::command]
pub fn create_project(
    state: tauri::State<'_, ProjectState>,
    name: String,
    description: Option<String>,
) -> Result<ProjectView, String> {
    lock(&state)?.create(&name, description.as_deref())
}

#[tauri::command]
pub fn list_projects(state: tauri::State<'_, ProjectState>) -> Result<ProjectListView, String> {
    lock(&state)?.list()
}

#[tauri::command]
pub fn open_project(
    state: tauri::State<'_, ProjectState>,
    id: String,
) -> Result<ProjectView, String> {
    lock(&state)?.open(&id)
}

#[tauri::command]
pub fn apply_project_changes(
    state: tauri::State<'_, ProjectState>,
    changes: String,
) -> Result<ProjectView, String> {
    lock(&state)?.apply_user_changes(&changes)
}

/// Confirms or rejects a requirement of the open project `project`.
/// `decision` is `confirm` or `reject`.
#[tauri::command]
pub fn decide_requirement(
    state: tauri::State<'_, ProjectState>,
    project: String,
    requirement: String,
    rev: u32,
    decision: RequirementDecision,
) -> Result<ProjectView, String> {
    lock(&state)?.decide_requirement(&project, &requirement, rev, decision)
}

/// Approves or archives a plan of the open project `project`. `decision` is
/// `approve` or `archive`.
#[tauri::command]
pub fn decide_plan(
    state: tauri::State<'_, ProjectState>,
    project: String,
    plan: String,
    rev: u32,
    decision: PlanDecision,
) -> Result<ProjectView, String> {
    lock(&state)?.decide_plan(&project, &plan, rev, decision)
}

#[tauri::command]
pub fn close_project(state: tauri::State<'_, ProjectState>) -> Result<(), String> {
    lock(&state)?.close()
}

#[tauri::command]
pub fn project_history(state: tauri::State<'_, ProjectState>) -> Result<HistoryView, String> {
    lock(&state)?.history()
}

#[tauri::command]
pub fn plan_project_rollback(
    state: tauri::State<'_, ProjectState>,
    revision: i64,
) -> Result<RollbackPlanView, String> {
    lock(&state)?.plan_rollback(revision)
}

/// Runs the rollback the user approved in the interface. Only the plan last
/// returned by `plan_project_rollback` can be approved.
#[tauri::command]
pub fn roll_back_project(
    state: tauri::State<'_, ProjectState>,
    target_revision: i64,
    current_revision: i64,
) -> Result<ProjectView, String> {
    lock(&state)?.roll_back(target_revision, current_revision)
}

/// Cancels the review of a rollback: the plan last returned by
/// `plan_project_rollback` can no longer be approved.
#[tauri::command]
pub fn cancel_project_rollback(state: tauri::State<'_, ProjectState>) -> Result<(), String> {
    lock(&state)?.cancel_rollback();
    Ok(())
}

#[tauri::command]
pub fn recover_project_rollback(
    state: tauri::State<'_, ProjectState>,
) -> Result<ProjectView, String> {
    lock(&state)?.recover_rollback()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use text2create_ir::scalar::Digest;
    use text2create_store::{INTERRUPTED, TaskState, Transition};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "text2create-app-test-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const RENAME: &str = r#"{"inputs": [], "operations": [{"op": "set_project_info", "name": "Renamed", "description": null}]}"#;

    #[test]
    fn create_change_close_and_reopen_after_restart() {
        let dir = TempDir::new("roundtrip");
        let mut service = ProjectService::new(dir.0.clone());
        let created = service.create("Fan controller", Some("Example.")).unwrap();
        let changed = service.apply_user_changes(RENAME).unwrap();
        assert_eq!(changed.document.project.name.as_str(), "Renamed");
        service.close().unwrap();
        drop(service);

        let mut restarted = ProjectService::new(dir.0.clone());
        let list = restarted.list().unwrap();
        assert_eq!(list.projects.len(), 1);
        assert_eq!(
            (list.projects[0].id.as_str(), list.projects[0].name.as_str()),
            (created.id.as_str(), "Renamed")
        );
        let reopened = restarted.open(&created.id).unwrap();
        assert_eq!(reopened.document, changed.document);
    }

    #[test]
    fn frontend_input_is_validated() {
        let dir = TempDir::new("validation");
        let mut service = ProjectService::new(dir.0.clone());
        assert!(service.create(" padded", None).is_err());
        assert!(service.create(&"x".repeat(121), None).is_err());
        assert!(service.open("../outside").is_err());
        assert!(
            service
                .open("prj_01930000-0000-7000-8000-0000000000ff")
                .unwrap_err()
                .contains("does not exist")
        );
        assert_eq!(
            service.apply_user_changes(RENAME).unwrap_err(),
            "No project is open."
        );
        service.create("Valid", None).unwrap();
        // Repeated keys are rejected, not collapsed.
        let repeated = RENAME.replace(
            r#""name": "Renamed","#,
            r#""name": "Renamed", "name": "Other","#,
        );
        assert!(
            service
                .apply_user_changes(&repeated)
                .unwrap_err()
                .contains("repeated key")
        );
        // The frontend cannot choose the actor.
        let with_actor = RENAME.replace(
            r#"{"inputs": [],"#,
            r#"{"actor": {"type": "system", "component": "x"}, "inputs": [],"#,
        );
        assert!(
            service
                .apply_user_changes(&with_actor)
                .unwrap_err()
                .contains("unknown field")
        );
        // Nothing was written to the database by the rejected calls.
        assert_eq!(service.list().unwrap().projects[0].name, "Valid");
    }

    const REQUIREMENT: &str = r#"{"inputs": [], "operations": [{"op": "add_requirement", "kind": "functional", "priority": "must", "title": "Fan", "statement": "The fan turns on.", "origin": {"type": "user", "quote": "fan"}, "acceptance": []}]}"#;

    fn plan_changes(requirement: &str, sketch: &str, declare: bool) -> String {
        let mut operations = Vec::new();
        if declare {
            operations.push(serde_json::json!({"op": "declare_domain", "domain": "embedded"}));
        }
        operations.push(serde_json::json!(
            {"op": "add_plan", "goal": "Write the firmware.", "tasks": [{
                "title": "Write the sketch", "action": "embedded.generate_firmware",
                "params": {"sketch": sketch}, "depends_on": [], "inputs": [],
                "expected_outputs": [], "addresses": [{"id": requirement}]
            }]}
        ));
        serde_json::json!({"inputs": [], "operations": operations}).to_string()
    }

    #[test]
    fn requirements_are_confirmed_or_rejected_as_seen() {
        let dir = TempDir::new("decide-requirement");
        let mut service = ProjectService::new(dir.0.clone());
        let id = service.create("Fan", None).unwrap().id;
        let view = service.apply_user_changes(REQUIREMENT).unwrap();
        let requirement = &view.document.requirements[0];
        let (rid, rev) = (requirement.id.to_string(), requirement.provenance.rev);

        let confirmed = service
            .decide_requirement(&id, &rid, rev, RequirementDecision::Confirm)
            .unwrap();
        let requirement = &confirmed.document.requirements[0];
        assert!(matches!(
            requirement.status,
            text2create_ir::model::RequirementStatus::Confirmed { .. }
        ));
        let record = confirmed.document.provenance.last().unwrap();
        assert_eq!(record.activity, Activity::UserEdit {});
        // A decision made on an older revision is refused.
        assert_eq!(
            service
                .decide_requirement(&id, &rid, rev, RequirementDecision::Reject)
                .unwrap_err(),
            "The requirement changed after it was shown. Review it again."
        );
        assert!(
            service
                .decide_requirement(&id, "not-an-id", rev, RequirementDecision::Reject)
                .is_err()
        );
        assert_eq!(
            service
                .decide_requirement(
                    "prj_01930000-0000-7000-8000-0000000000ff",
                    &rid,
                    rev,
                    RequirementDecision::Reject
                )
                .unwrap_err(),
            "Another project is open now. Nothing was changed."
        );
        let rejected = service
            .decide_requirement(
                &id,
                &rid,
                requirement.provenance.rev,
                RequirementDecision::Reject,
            )
            .unwrap();
        assert!(matches!(
            rejected.document.requirements[0].status,
            text2create_ir::model::RequirementStatus::Rejected { .. }
        ));
    }

    #[test]
    fn opening_a_project_fails_the_runs_a_restart_interrupted() {
        let dir = TempDir::new("interrupted-runs");
        let mut service = ProjectService::new(dir.0.clone());
        let id = service.create("Fan", None).unwrap().id;
        let view = service.apply_user_changes(REQUIREMENT).unwrap();
        let requirement = &view.document.requirements[0];
        let rid = requirement.id.to_string();
        service
            .decide_requirement(
                &id,
                &rid,
                requirement.provenance.rev,
                RequirementDecision::Confirm,
            )
            .unwrap();
        let view = service
            .apply_user_changes(&plan_changes(&rid, "firmware/fan/fan.ino", true))
            .unwrap();
        let plan = &view.document.plans[0];
        let (plan, task) = (plan.id, plan.tasks[0].id);
        let view = service
            .decide_plan(
                &id,
                &plan.to_string(),
                view.document.plans[0].provenance.rev,
                PlanDecision::Approve,
            )
            .unwrap();
        assert!(matches!(
            view.document.plans[0].status,
            text2create_ir::model::PlanStatus::Approved { .. }
        ));
        // A task starts, and the application stops while it runs.
        let now = SystemClock.now();
        let project = service.current.as_mut().unwrap();
        let execution = project
            .start_execution(plan, &now, &mut UuidV7Generator)
            .unwrap()
            .id;
        let request = Digest::try_from(format!("sha256:{}", "a".repeat(64))).unwrap();
        project
            .transition_task(execution, task, Transition::Start { request }, &now)
            .unwrap();
        drop(service);

        let mut service = ProjectService::new(dir.0.clone());
        service.open(&id).unwrap();
        let run = service
            .current
            .as_ref()
            .unwrap()
            .current_execution()
            .unwrap()
            .unwrap()
            .tasks[0]
            .clone();
        assert!(matches!(
            run.state,
            TaskState::Failed { ref reason, .. } if reason == INTERRUPTED
        ));
    }

    #[test]
    fn only_plans_that_pass_the_tool_check_are_approved() {
        let dir = TempDir::new("decide-plan");
        let mut service = ProjectService::new(dir.0.clone());
        let id = service.create("Fan", None).unwrap().id;
        let view = service.apply_user_changes(REQUIREMENT).unwrap();
        let requirement = &view.document.requirements[0];
        let rid = requirement.id.to_string();
        service
            .decide_requirement(
                &id,
                &rid,
                requirement.provenance.rev,
                RequirementDecision::Confirm,
            )
            .unwrap();

        // A task whose parameters the tool refuses.
        let view = service
            .apply_user_changes(&plan_changes(&rid, "firmware/fan.ino", true))
            .unwrap();
        let plan = &view.document.plans[0];
        let error = service
            .decide_plan(
                &id,
                &plan.id.to_string(),
                plan.provenance.rev,
                PlanDecision::Approve,
            )
            .unwrap_err();
        assert!(
            error.starts_with("The plan cannot be approved: "),
            "{error}"
        );
        assert!(error.contains("named after its folder"), "{error}");
        let archived = service
            .decide_plan(
                &id,
                &plan.id.to_string(),
                plan.provenance.rev,
                PlanDecision::Archive,
            )
            .unwrap();
        assert!(matches!(
            archived.document.plans[0].status,
            text2create_ir::model::PlanStatus::Archived { .. }
        ));

        let view = service
            .apply_user_changes(&plan_changes(&rid, "firmware/fan/fan.ino", false))
            .unwrap();
        let plan = view
            .document
            .plans
            .iter()
            .find(|p| p.status == text2create_ir::model::PlanStatus::Draft {})
            .unwrap();
        assert!(
            service
                .decide_plan(
                    &id,
                    &plan.id.to_string(),
                    plan.provenance.rev + 1,
                    PlanDecision::Approve
                )
                .unwrap_err()
                .contains("changed after it was shown")
        );
        let approved = service
            .decide_plan(
                &id,
                &plan.id.to_string(),
                plan.provenance.rev,
                PlanDecision::Approve,
            )
            .unwrap();
        assert!(
            approved
                .document
                .plans
                .iter()
                .any(|p| matches!(p.status, text2create_ir::model::PlanStatus::Approved { .. }))
        );
        // A requirement that an approved plan addresses cannot be rejected.
        let requirement = &approved.document.requirements[0];
        assert!(
            service
                .decide_requirement(
                    &id,
                    &rid,
                    requirement.provenance.rev,
                    RequirementDecision::Reject
                )
                .is_err()
        );
    }

    /// A domain whose version 2 renamed the payload field `pin` to `gpio`.
    struct Sensor(u32);

    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1 {
        pin: u32,
    }
    impl text2create_ir::domain::EntityPayload for V1 {}

    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V2 {
        gpio: u32,
    }
    impl text2create_ir::domain::EntityPayload for V2 {}

    impl text2create_ir::domain::DomainCodec for Sensor {
        fn id(&self) -> &'static str {
            "sensor"
        }
        fn version(&self) -> u32 {
            self.0
        }
        fn entity_kinds(&self) -> &'static [&'static str] {
            &["probe"]
        }
        fn normalize_entity(
            &self,
            _kind: &str,
            data: &serde_json::Value,
        ) -> Result<text2create_ir::domain::NormalizedPayload, text2create_ir::domain::DomainError>
        {
            use text2create_ir::domain::normalize_typed;
            if self.0 == 1 {
                normalize_typed::<V1>(data)
            } else {
                normalize_typed::<V2>(data)
            }
        }
        fn migrate_entity(
            &self,
            _kind: &str,
            _from: u32,
            data: serde_json::Value,
        ) -> Result<serde_json::Value, text2create_ir::domain::DomainError> {
            Ok(serde_json::json!({"gpio": data["pin"]}))
        }
    }

    fn sensor(version: u32) -> DomainRegistry {
        DomainRegistry::new().register(Sensor(version)).unwrap()
    }

    #[test]
    fn an_older_project_is_never_migrated_without_approval() {
        let dir = TempDir::new("migration");
        let mut old = ProjectService::with_registry(dir.0.clone(), sensor(1));
        let created = old.create("Probe", None).unwrap();
        old.apply_user_changes(
            r#"{"inputs": [], "operations": [{"op": "declare_domain", "domain": "sensor"},
            {"op": "add_entity", "kind": "sensor.probe", "name": "Probe", "data": {"pin": 4}}]}"#,
        )
        .unwrap();
        old.close().unwrap();
        let project = dir.0.join(&created.id);
        let database = project.join(text2create_store::DATABASE_FILE);
        let before = fs::read(&database).unwrap();

        let mut new = ProjectService::with_registry(dir.0.clone(), sensor(2));
        let error = new.open(&created.id).unwrap_err();
        assert!(error.contains("domain `sensor` 1 to 2"), "{error}");
        assert!(error.contains("approval"), "{error}");
        assert!(error.contains("not changed"), "{error}");
        // Opening again gives the same answer; nothing was migrated or backed up.
        assert_eq!(new.open(&created.id).unwrap_err(), error);
        assert_eq!(fs::read(&database).unwrap(), before);
        assert!(!project.join(text2create_store::BACKUPS_DIRECTORY).exists());
        assert!(new.apply_user_changes("{}").is_err(), "no project is open");
        // The version that saved it still opens it.
        old.open(&created.id).unwrap();
    }

    #[test]
    fn changes_requested_by_the_frontend_are_user_edits() {
        let dir = TempDir::new("source");
        let mut service = ProjectService::new(dir.0.clone());
        service.create("Attributed", None).unwrap();
        let view = service.apply_user_changes(RENAME).unwrap();
        assert_eq!(view.document.provenance.len(), 2);
        assert!(
            view.document
                .provenance
                .iter()
                .all(|p| p.actor == text2create_ir::model::Actor::User {})
        );
    }

    #[test]
    fn opening_a_project_flags_artifacts_changed_outside_text2create() {
        use text2create_store::{ArtifactWrite, FILES_DIRECTORY, WriteMode};
        let dir = TempDir::new("artifacts");
        let mut service = ProjectService::new(dir.0.clone());
        let created = service.create("Artifacts", None).unwrap();
        let view = service
            .apply_user_changes(
                r#"{"inputs": [], "operations": [
                {"op": "add_artifact", "kind": "core.document", "path": "a.md", "ownership": "generated"},
                {"op": "add_artifact", "kind": "core.document", "path": "b.md", "ownership": "generated"}]}"#,
            )
            .unwrap();
        assert_eq!(view.artifacts, None);
        let ids: Vec<_> = view.document.artifacts.iter().map(|a| a.id).collect();
        for &artifact in &ids {
            let (clock, generator) = (&mut service.clock, &mut service.ids);
            service
                .current
                .as_mut()
                .unwrap()
                .write_artifact(
                    &Source::user_edit(),
                    ArtifactWrite {
                        artifact,
                        bytes: b"generated",
                        mode: WriteMode::Create,
                        inputs: Vec::new(),
                    },
                    clock,
                    generator,
                )
                .unwrap();
        }
        let recorded = service
            .current
            .as_ref()
            .unwrap()
            .project()
            .document()
            .clone();
        service.close().unwrap();
        let files = dir.0.join(&created.id).join(FILES_DIRECTORY);
        fs::write(files.join("b.md"), b"edited").unwrap();

        let opened = service.open(&created.id).unwrap();
        let statuses: Vec<_> = opened
            .artifacts
            .unwrap()
            .into_iter()
            .map(|c| (c.path, c.status, c.digest.is_some()))
            .collect();
        assert_eq!(
            statuses,
            [
                ("a.md".to_owned(), "unchanged", false),
                ("b.md".to_owned(), "changed", true)
            ]
        );
        // The difference is reported, not recorded.
        assert_eq!(opened.document, recorded);
    }

    /// A service with an open project that has a generated artifact `g.md`
    /// written with `one` (entry 3) and then `two` (entry 4), and a rename
    /// (entry 5).
    fn history_fixture(dir: &TempDir) -> ProjectService {
        use text2create_store::{ArtifactWrite, WriteMode};
        let mut service = ProjectService::new(dir.0.clone());
        service.create("History", None).unwrap(); // 1
        let view = service
            .apply_user_changes(
                r#"{"inputs": [], "operations": [
                {"op": "add_artifact", "kind": "core.document", "path": "g.md", "ownership": "generated"}]}"#,
            )
            .unwrap(); // 2
        let artifact = view.document.artifacts[0].id;
        for (bytes, mode) in [
            (&b"one"[..], WriteMode::Create),
            (
                &b"two"[..],
                WriteMode::Replace {
                    expected: Digest::try_from(
                        "sha256:7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed"
                            .to_owned(),
                    )
                    .unwrap(),
                },
            ),
        ] {
            let (clock, generator) = (&mut service.clock, &mut service.ids);
            service
                .current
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
                    generator,
                )
                .unwrap(); // 3, 4
        }
        service.apply_user_changes(RENAME).unwrap(); // 5
        service
    }

    fn file(dir: &TempDir, service: &ProjectService) -> Vec<u8> {
        let id = service.current.as_ref().unwrap().id().to_string();
        fs::read(dir.0.join(id).join("files/g.md")).unwrap()
    }

    #[test]
    fn the_history_lists_entries_newest_first_with_their_operations() {
        let dir = TempDir::new("history");
        let service = history_fixture(&dir);
        let history = service.history().unwrap();
        let summary: Vec<_> = history
            .entries
            .iter()
            .map(|e| {
                let ops: Vec<String> = e
                    .operations
                    .iter()
                    .map(|op| {
                        serde_json::to_value(op).unwrap()["op"]
                            .as_str()
                            .unwrap()
                            .to_owned()
                    })
                    .collect();
                (e.revision, ops, e.not_restorable)
            })
            .collect();
        assert_eq!(
            summary,
            [
                (5, vec!["set_project_info".to_owned()], Some("current")),
                (4, vec!["record_artifact_content".to_owned()], None),
                (3, vec!["record_artifact_content".to_owned()], None),
                (2, vec!["add_artifact".to_owned()], None),
                (1, vec![], None),
            ]
        );
        assert!(
            history
                .entries
                .iter()
                .all(|e| e.provenance.actor == text2create_ir::model::Actor::User {})
        );
        // The provenance record is serialized as the frontend expects.
        let json = serde_json::to_value(&history).unwrap();
        assert_eq!(
            json["entries"][0]["provenance"]["activity"]["type"],
            "user_edit"
        );
        assert_eq!(json["entries"][0]["operations"][0]["name"], "Renamed");
    }

    #[test]
    fn only_the_reviewed_plan_can_be_approved() {
        let dir = TempDir::new("approval");
        let mut service = history_fixture(&dir);

        // Without a reviewed plan, nothing runs.
        let error = service.roll_back(3, 5).unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");

        let plan = service.plan_rollback(3).unwrap();
        assert_eq!((plan.target_revision, plan.current_revision), (3, 5));
        assert_eq!(plan.parts, ["project"]);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(
            (plan.files[0].path.as_str(), plan.files[0].action),
            ("g.md", "replace")
        );
        assert!(plan.blockers.is_empty());
        // Another target than the reviewed one is refused, and the review
        // is used up.
        let error = service.roll_back(2, 5).unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");
        let error = service.roll_back(3, 5).unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");

        // Any other operation clears the review.
        service.plan_rollback(3).unwrap();
        service
            .apply_user_changes(RENAME.replace("Renamed", "Again").as_str())
            .unwrap();
        let error = service.roll_back(3, 5).unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");
        assert_eq!(service.history().unwrap().entries.len(), 6);
    }

    #[test]
    fn a_cancelled_plan_cannot_be_approved_and_nothing_changes() {
        let dir = TempDir::new("cancel");
        let mut service = history_fixture(&dir);
        let snapshot = |service: &ProjectService| {
            let project = service.current.as_ref().unwrap();
            (
                serde_json::to_value(&view(project).unwrap().document).unwrap(),
                serde_json::to_value(service.history().unwrap()).unwrap(),
                file(&dir, service),
            )
        };
        let before = snapshot(&service);

        let plan = service.plan_rollback(3).unwrap();
        assert!(plan.blockers.is_empty());
        service.cancel_rollback();
        assert_eq!(snapshot(&service), before);
        let error = service
            .roll_back(plan.target_revision, plan.current_revision)
            .unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");
        assert_eq!(snapshot(&service), before);
        // Cancelling without a reviewed plan changes nothing either.
        service.cancel_rollback();
        assert_eq!(snapshot(&service), before);
    }

    #[test]
    fn an_approved_rollback_restores_the_project_and_its_file() {
        let dir = TempDir::new("rollback");
        let mut service = history_fixture(&dir);
        let plan = service.plan_rollback(3).unwrap();
        let view = service
            .roll_back(plan.target_revision, plan.current_revision)
            .unwrap();
        assert_eq!(view.document.project.name.as_str(), "History");
        assert_eq!(file(&dir, &service), b"one");
        let checks = view.artifacts.unwrap();
        assert_eq!(checks[0].status, "unchanged");
        assert_eq!(view.interrupted_rollback, None);
        let history = service.history().unwrap();
        assert_eq!(history.entries.len(), 6);
        assert!(history.entries[0].operations.is_empty());
        assert!(matches!(
            history.entries[0].provenance.activity,
            Activity::Restore { .. }
        ));
    }

    #[test]
    fn a_rollback_reviewed_before_a_change_outside_text2create_is_refused() {
        let dir = TempDir::new("outdated");
        let mut service = history_fixture(&dir);
        let plan = service.plan_rollback(3).unwrap();
        let id = service.current.as_ref().unwrap().id().to_string();
        let path = dir.0.join(id).join("files/g.md");
        fs::write(&path, b"external").unwrap();
        let error = service
            .roll_back(plan.target_revision, plan.current_revision)
            .unwrap_err();
        assert!(error.contains("changed after you reviewed"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"external");
        // Planning again shows the blocker, and a blocked plan cannot be
        // approved.
        let plan = service.plan_rollback(3).unwrap();
        assert_eq!(plan.blockers.len(), 1);
        assert!(plan.blockers[0].contains("changed outside Text2Create"));
        let error = service
            .roll_back(plan.target_revision, plan.current_revision)
            .unwrap_err();
        assert!(error.contains("not reviewed"), "{error}");
    }

    #[test]
    fn an_interrupted_rollback_is_shown_and_recovered() {
        let dir = TempDir::new("interrupted");
        let mut service = history_fixture(&dir);
        let id = service.current.as_ref().unwrap().id().to_string();
        service.close().unwrap();
        // A journal left by a rollback to entry 3 that stopped after
        // replacing the file: the document was not saved.
        let one = "sha256:7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed";
        let two = "sha256:3fc4ccfe745870e2c0d99f71f30ff0656c8dedd41cc1d7d3d376b0dbe685e2f3";
        let project = dir.0.join(&id);
        let artifact = {
            let view = service.open(&id).unwrap();
            service.close().unwrap();
            view.document.artifacts[0].id.to_string()
        };
        rusqlite::Connection::open(project.join(text2create_store::DATABASE_FILE))
            .unwrap()
            .execute(
                "INSERT INTO rollback_journal (path, artifact, before, after) VALUES ('g.md', ?1, ?2, ?3)",
                [&artifact, two, one],
            )
            .unwrap();
        fs::write(project.join("files/g.md"), b"one").unwrap();

        let view = service.open(&id).unwrap();
        assert_eq!(
            view.interrupted_rollback,
            Some(vec![InterruptedFileView {
                path: "g.md".to_owned(),
                before: Some(two.to_owned()),
                after: Some(one.to_owned()),
                found: "after",
            }])
        );
        let error = service.apply_user_changes(RENAME).unwrap_err();
        assert!(error.contains("interrupted"), "{error}");

        let view = service.recover_rollback().unwrap();
        assert_eq!(view.interrupted_rollback, None);
        assert_eq!(file(&dir, &service), b"two");
        assert_eq!(view.artifacts.unwrap()[0].status, "unchanged");
        service.apply_user_changes(RENAME).unwrap();
    }
}
