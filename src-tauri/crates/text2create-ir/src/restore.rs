//! Restoring an earlier state of a project (ADR-0018). The history is stored
//! outside the IR; see [`Project::restore`].

use crate::domain::DomainRegistry;
use crate::history::{RecordChanges, StateError, record_changes};
use crate::ids::{ArtifactId, EntityId, LinkId, PlanId, ProvenanceId, RequirementId};
use crate::model::{
    Activity, Artifact, Entity, Link, Ownership, Plan, ProjectDocument, RecordProvenance,
    Requirement,
};
use crate::project::{LoadError, Project, parse_document};
use crate::scalar::Timestamp;
use crate::source::{Clock, IdGenerator, Source};
use crate::strict;
use crate::write::{WriteEnv, provenance_record, sort};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

/// The identifier of a record that has a revision and can be removed by a
/// rollback: a requirement, entity, artifact, link, or plan.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RevisedRecord(String);

macro_rules! revised_records {
    ($($id:ty),*) => {$(
        impl From<$id> for RevisedRecord {
            fn from(id: $id) -> Self {
                Self(id.to_string())
            }
        }
    )*};
}

revised_records!(RequirementId, EntityId, ArtifactId, LinkId, PlanId);

/// The highest revision that records had in earlier states of the project,
/// as known from its history. The store provides it; it is needed only for
/// records that the project no longer contains.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviousRevisions(BTreeMap<RevisedRecord, u32>);

impl PreviousRevisions {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `record` had revision `rev`. The highest revision of a
    /// record is kept.
    pub fn record(&mut self, record: impl Into<RevisedRecord>, rev: u32) {
        let highest = self.0.entry(record.into()).or_default();
        *highest = (*highest).max(rev);
    }

    /// Records the revisions of the previous versions that a history entry
    /// lists, in the form of [`Project::previous_versions`].
    pub fn record_previous_versions(&mut self, previous: &[u8]) -> Result<(), StateError> {
        let invalid = |message: String| StateError::Previous(message);
        let previous = strict::parse(previous).map_err(|e| invalid(e.to_string()))?;
        let Value::Object(previous) = previous else {
            return Err(invalid("not a JSON object".to_owned()));
        };
        for (collection, records) in previous {
            let parse: fn(&str) -> Option<RevisedRecord> = match collection.as_str() {
                "requirements" => |id| id.parse::<RequirementId>().ok().map(Into::into),
                "entities" => |id| id.parse::<EntityId>().ok().map(Into::into),
                "artifacts" => |id| id.parse::<ArtifactId>().ok().map(Into::into),
                "links" => |id| id.parse::<LinkId>().ok().map(Into::into),
                "plans" => |id| id.parse::<PlanId>().ok().map(Into::into),
                // Validation results have no revision.
                _ => continue,
            };
            let Value::Object(records) = records else {
                return Err(invalid(format!("`{collection}` is not an object")));
            };
            for (id, record) in records {
                if record.is_null() {
                    continue;
                }
                let record_id =
                    parse(&id).ok_or_else(|| invalid(format!("`{id}` is not an identifier")))?;
                let rev = record
                    .pointer("/provenance/rev")
                    .and_then(Value::as_u64)
                    .and_then(|rev| u32::try_from(rev).ok())
                    .ok_or_else(|| invalid(format!("`{id}` has no valid revision")))?;
                self.record(record_id, rev);
            }
        }
        Ok(())
    }

    fn get(&self, record: impl Into<RevisedRecord>) -> u32 {
        self.0.get(&record.into()).copied().unwrap_or(0)
    }
}

/// Why a restore was rejected. The project is unchanged.
#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("not permitted: {0}")]
    NotPermitted(&'static str),
    /// The target of the restore source is not a provenance record of the project.
    #[error("provenance record `{0}` does not exist")]
    UnknownTarget(ProvenanceId),
    /// The target state could not be parsed, or it has a format or domain
    /// version that this build cannot write.
    #[error("invalid target state: {0}")]
    InvalidTarget(#[source] LoadError),
    #[error("the target state does not fit the project: {0}")]
    TargetMismatch(&'static str),
    /// Keeping a `user`-owned artifact conflicts with the target state.
    #[error("artifact `{artifact}` {reason}")]
    UserArtifactConflict {
        artifact: ArtifactId,
        reason: &'static str,
    },
    /// A kept `user`-owned artifact has the same path as an artifact of the
    /// target state, ignoring letter case.
    #[error("user-owned artifact `{kept}` and artifact `{other}` have the same path")]
    PathConflict { kept: ArtifactId, other: ArtifactId },
    /// A record that the restore changes already has the highest possible
    /// revision, so a new revision would name two different contents.
    #[error("record `{record}` has the highest possible revision")]
    RevisionOverflow { record: String },
    /// The project already has the target state.
    #[error("the project already has the target state")]
    Unchanged,
    /// The restored project failed the loading pipeline.
    #[error("the restored project is invalid: {0}")]
    Invalid(#[source] LoadError),
}

/// The result of a restore, computed without changing the project
/// ([`Project::preview_restore`]).
#[derive(Clone, Debug)]
pub struct RestorePreview {
    /// The project after the restore. Its new provenance record is a
    /// placeholder: the restore itself adds one with the time and identifier
    /// of the actual change.
    pub project: Project,
    /// The records that the restore changes, removes, or brings back.
    pub changes: RecordChanges,
    /// The `user`-owned artifacts of the project, which the restore keeps as
    /// they are.
    pub kept: Vec<KeptArtifact>,
}

/// A `user`-owned artifact that a restore keeps as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptArtifact {
    pub artifact: ArtifactId,
    pub target: KeptTarget,
}

/// How the target state of a restore compares with a kept artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptTarget {
    /// The target state does not contain the artifact.
    Absent,
    /// The target state has another version of the artifact, for example
    /// other recorded content.
    Different,
    /// The target state has the same artifact, apart from its provenance.
    Same,
}

/// The clock and identifiers of the placeholder provenance record of a
/// preview.
struct Placeholder(Timestamp);

impl Clock for Placeholder {
    fn now(&mut self) -> Timestamp {
        self.0.clone()
    }
}

impl IdGenerator for Placeholder {
    fn next_uuid(&mut self) -> uuid::Uuid {
        uuid::Uuid::nil()
    }
}

impl Project {
    /// Computes what [`Project::restore`] of `target`, the state after the
    /// change recorded by `target_provenance`, would do, with the same
    /// rules and checks, without changing the project. Fails with the error
    /// that the restore would fail with.
    pub fn preview_restore(
        &self,
        target_provenance: ProvenanceId,
        target: &[u8],
        previous: &PreviousRevisions,
        registry: &DomainRegistry,
    ) -> Result<RestorePreview, RestoreError> {
        let latest = self.document.provenance.iter().map(|p| &p.at).max();
        let mut placeholder = Placeholder(latest.cloned().unwrap_or_else(|| {
            Timestamp::try_from("1970-01-01T00:00:00.000Z".to_owned()).expect("a valid timestamp")
        }));
        let mut ids = Placeholder(placeholder.0.clone());
        let mut project = self.clone();
        project.restore(
            &Source::user_restore(target_provenance),
            target,
            previous,
            &mut WriteEnv {
                registry,
                clock: &mut placeholder,
                ids: &mut ids,
            },
        )?;
        let target = parse_document(target, registry).map_err(RestoreError::InvalidTarget)?;
        let kept = self
            .document
            .artifacts
            .iter()
            .filter(|a| a.ownership == Ownership::User)
            .map(|artifact| {
                let found = target.artifacts.iter().find(|a| a.id == artifact.id);
                let target = match found {
                    None => KeptTarget::Absent,
                    Some(other) => {
                        let mut other = other.clone();
                        other.provenance = artifact.provenance.clone();
                        if other == *artifact {
                            KeptTarget::Same
                        } else {
                            KeptTarget::Different
                        }
                    }
                };
                KeptArtifact {
                    artifact: artifact.id,
                    target,
                }
            })
            .collect();
        Ok(RestorePreview {
            changes: record_changes(self, &project),
            project,
            kept,
        })
    }

    /// Restores the state after the change recorded by the target of
    /// `source`, which must come from [`Source::user_restore`].
    ///
    /// `target` is the canonical JSON of that state with an empty provenance
    /// list, as rebuilt by the store from the history after checking its
    /// digest. `previous` holds the highest earlier revisions of records the
    /// project no longer contains. The restore is a new change of the
    /// current project:
    ///
    /// - Every existing provenance record is kept, and exactly one is added,
    ///   with the user as actor and a `restore` activity that names the
    ///   provenance record of the target state.
    /// - Records that differ from the target state get its content,
    ///   `rev + 1`, and the new provenance record as `modified`. `created` is
    ///   kept, and records that do not change keep their provenance.
    ///   A record already at the highest possible revision cannot change, so
    ///   the restore is rejected with [`RestoreError::RevisionOverflow`].
    /// - Records the target state does not contain are removed, and records
    ///   it contains that the project no longer has return. A returning
    ///   record continues from its highest earlier revision, so a revision
    ///   never names two different contents.
    /// - `user`-owned artifacts are kept as they are in the project, also when
    ///   the target state does not contain them or records other content for
    ///   them.
    /// - The result passes the complete loading pipeline.
    ///
    /// A restore is not a change set operation: change sets still cannot
    /// remove records. Returns the identifier of the new provenance record.
    /// On error, the project is unchanged.
    pub fn restore(
        &mut self,
        source: &Source,
        target: &[u8],
        previous: &PreviousRevisions,
        env: &mut WriteEnv<'_>,
    ) -> Result<ProvenanceId, RestoreError> {
        let Activity::Restore { target: state } = source.activity else {
            return Err(RestoreError::NotPermitted(
                "a restore needs a restore source from the user",
            ));
        };
        if !source.is_user() {
            return Err(RestoreError::NotPermitted("only the user can restore"));
        }
        let current = &self.document;
        if !current.provenance.iter().any(|p| p.id == state) {
            return Err(RestoreError::UnknownTarget(state));
        }
        let target = parse_document(target, env.registry).map_err(RestoreError::InvalidTarget)?;
        if target.project.id != current.project.id {
            return Err(RestoreError::TargetMismatch(
                "it belongs to another project",
            ));
        }
        if !target.provenance.is_empty() {
            return Err(RestoreError::TargetMismatch(
                "it must not contain provenance records",
            ));
        }

        let provenance = ProvenanceId::from_uuid(env.ids.next_uuid());
        let artifacts = restore_artifacts(current, target.artifacts, previous, provenance)?;
        let mut project = target.project;
        if project.name != current.project.name
            || project.description != current.project.description
            || target.domains != current.domains
        {
            project.provenance = RecordProvenance {
                rev: next_revision(
                    current.project.provenance.rev.max(project.provenance.rev),
                    &project.id,
                )?,
                created: current.project.provenance.created,
                modified: provenance,
            };
        } else {
            project.provenance = current.project.provenance.clone();
        }
        let mut document = ProjectDocument {
            format: target.format,
            domains: target.domains,
            project,
            provenance: current.provenance.clone(),
            requirements: restore_records(
                &current.requirements,
                target.requirements,
                previous,
                provenance,
            )?,
            entities: restore_records(&current.entities, target.entities, previous, provenance)?,
            artifacts,
            links: restore_records(&current.links, target.links, previous, provenance)?,
            plans: restore_records(&current.plans, target.plans, previous, provenance)?,
            // Validation results are immutable, so they are taken as they are.
            validations: target.validations,
        };
        sort(&mut document);
        if document == *current {
            return Err(RestoreError::Unchanged);
        }
        document
            .provenance
            .push(provenance_record(provenance, source, Vec::new(), env.clock));
        sort(&mut document);

        // The complete loading pipeline, as for a document read from disk.
        let restored = Project { document };
        let restored = Project::load(restored.to_canonical_json().as_bytes(), env.registry)
            .map_err(RestoreError::Invalid)?;
        // Append-only provenance: the existing records are kept unchanged.
        debug_assert!(
            current
                .provenance
                .iter()
                .all(|p| restored.document.provenance.contains(p))
        );
        *self = restored;
        Ok(provenance)
    }
}

/// A record with a revision.
trait Revised: Clone + PartialEq {
    type Id: Copy + Ord + Display + Into<RevisedRecord>;
    fn id(&self) -> Self::Id;
    fn provenance(&self) -> &RecordProvenance;
    fn provenance_mut(&mut self) -> &mut RecordProvenance;
}

macro_rules! revised {
    ($($record:ty => $id:ty),*) => {$(
        impl Revised for $record {
            type Id = $id;
            fn id(&self) -> $id {
                self.id
            }
            fn provenance(&self) -> &RecordProvenance {
                &self.provenance
            }
            fn provenance_mut(&mut self) -> &mut RecordProvenance {
                &mut self.provenance
            }
        }
    )*};
}

revised!(
    Requirement => RequirementId,
    Entity => EntityId,
    Artifact => ArtifactId,
    Link => LinkId,
    Plan => PlanId
);

/// The records of the target state, with the provenance rules applied.
/// Records of `current` that the target state does not contain are dropped.
fn restore_records<T: Revised>(
    current: &[T],
    target: Vec<T>,
    previous: &PreviousRevisions,
    provenance: ProvenanceId,
) -> Result<Vec<T>, RestoreError> {
    let current: BTreeMap<T::Id, &T> = current.iter().map(|r| (r.id(), r)).collect();
    target
        .into_iter()
        .map(|mut record| {
            let old = current.get(&record.id()).copied();
            if let Some(old) = old {
                let mut same = record.clone();
                *same.provenance_mut() = old.provenance().clone();
                if same == *old {
                    return Ok(same);
                }
            }
            let highest = previous
                .get(record.id())
                .max(record.provenance().rev)
                .max(old.map_or(0, |o| o.provenance().rev));
            let created = old.map_or(record.provenance().created, |o| o.provenance().created);
            *record.provenance_mut() = RecordProvenance {
                rev: next_revision(highest, &record.id())?,
                created,
                modified: provenance,
            };
            Ok(record)
        })
        .collect()
}

/// The artifacts of the target state, with the `user`-owned artifacts of
/// `current` kept as they are.
fn restore_artifacts(
    current: &ProjectDocument,
    target: Vec<Artifact>,
    previous: &PreviousRevisions,
    provenance: ProvenanceId,
) -> Result<Vec<Artifact>, RestoreError> {
    let is_user = |a: &Artifact| a.ownership == Ownership::User;
    let kept: Vec<&Artifact> = current.artifacts.iter().filter(|a| is_user(a)).collect();
    let kept_ids: BTreeSet<ArtifactId> = kept.iter().map(|a| a.id).collect();
    let conflict = |artifact, reason| RestoreError::UserArtifactConflict { artifact, reason };
    for artifact in &target {
        match (is_user(artifact), kept_ids.contains(&artifact.id)) {
            (true, false) => {
                return Err(conflict(
                    artifact.id,
                    "is user-owned in the target state but not in the project",
                ));
            }
            (false, true) => {
                return Err(conflict(
                    artifact.id,
                    "is user-owned in the project but not in the target state",
                ));
            }
            _ => {}
        }
    }
    let others: Vec<Artifact> = target.into_iter().filter(|a| !is_user(a)).collect();
    let mut artifacts = restore_records(&current.artifacts, others, previous, provenance)?;
    for user in &kept {
        let path = folded(user.path.as_str());
        if let Some(other) = artifacts.iter().find(|a| folded(a.path.as_str()) == path) {
            return Err(RestoreError::PathConflict {
                kept: user.id,
                other: other.id,
            });
        }
    }
    artifacts.extend(kept.into_iter().cloned());
    Ok(artifacts)
}

/// The revision after `highest`. A revision is never reused, so the highest
/// possible revision cannot be followed.
fn next_revision(highest: u32, record: &impl Display) -> Result<u32, RestoreError> {
    highest
        .checked_add(1)
        .ok_or_else(|| RestoreError::RevisionOverflow {
            record: record.to_string(),
        })
}

/// Paths that differ only in letter case name one file on the default macOS
/// file system (ADR-0017).
fn folded(path: &str) -> String {
    path.to_lowercase()
}
