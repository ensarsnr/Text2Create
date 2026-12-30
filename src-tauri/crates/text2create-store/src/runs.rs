//! Approval decisions and the audit log of tool runs (#26, ADR-0034).
//!
//! The execution broker (`text2create-broker`) needs the user's approval of
//! every consequential run and reports everything it does or refuses. Both
//! refer to runs on this computer (program paths and digests) and are stored
//! in the project database, outside the Project IR, like task runs
//! (ADR-0008). They name the plan and the task of the run.
//!
//! - An [`ApprovalRecord`] is the user's decision about one run request,
//!   identified by the request's SHA-256 digest, together with the
//!   description the user saw; the digest must be the digest of that
//!   description. An approval is used at most once
//!   ([`OpenProject::take_approval`]), so a later run of the same request
//!   needs a new decision. Only the application creates approvals, from the
//!   user's decision; this crate cannot tell who decided.
//! - The audit log ([`OpenProject::record_audit`]) is append-only: this
//!   crate has no way to change or remove an entry.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use text2create_ir::ids::{PlanId, TaskId};
use text2create_ir::model::{PlanStatus, TaskDisposition};
use text2create_ir::scalar::{Digest, Timestamp};

use crate::artifacts::digest_bytes;
use crate::{OpenProject, StoreError};

/// The user's decision about a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approved,
    Rejected,
}

impl ApprovalDecision {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// The user's decision about one run request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalRecord {
    pub plan: PlanId,
    pub task: TaskId,
    /// The digest of `description`, which identifies the request.
    pub request: Digest,
    /// The request as the user saw it, in the broker's canonical JSON.
    pub description: String,
    pub decision: ApprovalDecision,
    pub decided_at: Timestamp,
}

/// A stored approval and whether a run used it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredApproval {
    pub record: ApprovalRecord,
    /// When a run took the approval, or `None` while it is unused.
    pub used_at: Option<Timestamp>,
}

/// Why an approval was not recorded. Nothing was stored.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ApprovalError {
    #[error("the approval does not match the request it describes")]
    DigestMismatch,
    #[error("the task {task} is not an active task of the plan {plan}")]
    UnknownTask { plan: PlanId, task: TaskId },
    #[error("the plan {0} is not approved")]
    PlanNotApproved(PlanId),
    #[error("this run was already decided and the decision has not been used yet")]
    AlreadyDecided,
}

/// Something the broker did or refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditEvent {
    /// A task was refused before anything ran.
    Refused {
        plan: PlanId,
        task: TaskId,
        reason: String,
    },
    /// An approval of the request was used.
    Approved {
        plan: PlanId,
        task: TaskId,
        request: Digest,
    },
    /// A rejection of the request was used; the task stops.
    Rejected {
        plan: PlanId,
        task: TaskId,
        request: Digest,
    },
    /// The program is being started. A start that fails is followed by a
    /// refusal.
    Started {
        plan: PlanId,
        task: TaskId,
        request: Digest,
    },
    /// The program ended with an exit code, or `None` if a signal ended it.
    Finished {
        plan: PlanId,
        task: TaskId,
        request: Digest,
        exit_code: Option<i32>,
    },
}

impl AuditEvent {
    pub fn plan(&self) -> PlanId {
        match self {
            Self::Refused { plan, .. }
            | Self::Approved { plan, .. }
            | Self::Rejected { plan, .. }
            | Self::Started { plan, .. }
            | Self::Finished { plan, .. } => *plan,
        }
    }

    pub fn task(&self) -> TaskId {
        match self {
            Self::Refused { task, .. }
            | Self::Approved { task, .. }
            | Self::Rejected { task, .. }
            | Self::Started { task, .. }
            | Self::Finished { task, .. } => *task,
        }
    }

    /// The columns `kind`, `request`, `reason`, and `exit_code`.
    fn columns(&self) -> (&'static str, Option<&str>, Option<&str>, Option<i32>) {
        match self {
            Self::Refused { reason, .. } => ("refused", None, Some(reason), None),
            Self::Approved { request, .. } => ("approved", Some(request.as_str()), None, None),
            Self::Rejected { request, .. } => ("rejected", Some(request.as_str()), None, None),
            Self::Started { request, .. } => ("started", Some(request.as_str()), None, None),
            Self::Finished {
                request, exit_code, ..
            } => ("finished", Some(request.as_str()), None, *exit_code),
        }
    }
}

/// An entry of the audit log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEntry {
    /// The position in the log, increasing with every entry.
    pub sequence: i64,
    pub at: Timestamp,
    pub event: AuditEvent,
}

impl OpenProject {
    /// Records the user's decision about a run request. The request's
    /// digest must be the digest of its description, its task an active
    /// task of an approved plan of the project, and no unused decision about
    /// the same request may exist.
    pub fn record_approval(&mut self, record: &ApprovalRecord) -> Result<(), StoreError> {
        if digest_bytes(record.description.as_bytes()).0 != record.request {
            return Err(ApprovalError::DigestMismatch.into());
        }
        let unknown = || ApprovalError::UnknownTask {
            plan: record.plan,
            task: record.task,
        };
        let plan = self
            .project
            .document()
            .plans
            .iter()
            .find(|p| p.id == record.plan)
            .ok_or_else(unknown)?;
        if !matches!(plan.status, PlanStatus::Approved { .. }) {
            return Err(ApprovalError::PlanNotApproved(record.plan).into());
        }
        if !plan
            .tasks
            .iter()
            .any(|t| t.id == record.task && matches!(t.disposition, TaskDisposition::Active {}))
        {
            return Err(unknown().into());
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: bool = transaction.query_row(
            "SELECT EXISTS (SELECT 1 FROM approvals WHERE request = ?1 AND used_at IS NULL)",
            [record.request.as_str()],
            |r| r.get(0),
        )?;
        if pending {
            return Err(ApprovalError::AlreadyDecided.into());
        }
        transaction.execute(
            "INSERT INTO approvals (plan, task, request, description, decision, decided_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                record.plan.to_string(),
                record.task.to_string(),
                record.request.as_str(),
                record.description,
                record.decision.as_str(),
                record.decided_at.as_str(),
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Takes the unused decision about the request `request`, if there is
    /// one, and marks it as used at `at`, so that no other run uses it.
    pub fn take_approval(
        &mut self,
        request: &Digest,
        at: &Timestamp,
    ) -> Result<Option<ApprovalRecord>, StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found = transaction
            .query_row(
                "SELECT id, plan, task, request, description, decision, decided_at
                 FROM approvals WHERE request = ?1 AND used_at IS NULL",
                [request.as_str()],
                |r| Ok((r.get::<_, i64>(0)?, approval_columns(r, 1)?)),
            )
            .optional()?;
        let Some((id, columns)) = found else {
            return Ok(None);
        };
        transaction.execute(
            "UPDATE approvals SET used_at = ?1 WHERE id = ?2",
            params![at.as_str(), id],
        )?;
        let record = columns.parse()?;
        transaction.commit()?;
        Ok(Some(record))
    }

    /// Every recorded decision, oldest first.
    pub fn approvals(&self) -> Result<Vec<StoredApproval>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT plan, task, request, description, decision, decided_at, used_at
             FROM approvals ORDER BY id",
        )?;
        let rows = statement.query_map([], |r| {
            Ok((approval_columns(r, 0)?, r.get::<_, Option<String>>(6)?))
        })?;
        let mut approvals = Vec::new();
        for row in rows {
            let (columns, used_at) = row?;
            approvals.push(StoredApproval {
                record: columns.parse()?,
                used_at: used_at.map(|t| parse(t, "time")).transpose()?,
            });
        }
        Ok(approvals)
    }

    /// Appends `event` to the audit log.
    pub fn record_audit(&self, at: &Timestamp, event: &AuditEvent) -> Result<(), StoreError> {
        let (kind, request, reason, exit_code) = event.columns();
        self.connection.execute(
            "INSERT INTO audit_log (at, plan, task, kind, request, reason, exit_code)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                at.as_str(),
                event.plan().to_string(),
                event.task().to_string(),
                kind,
                request,
                reason,
                exit_code,
            ],
        )?;
        Ok(())
    }

    /// The audit log, oldest entry first.
    pub fn audit_log(&self) -> Result<Vec<AuditEntry>, StoreError> {
        let mut statement = self.connection.prepare(
            "SELECT sequence, at, plan, task, kind, request, reason, exit_code
             FROM audit_log ORDER BY sequence",
        )?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<i32>>(7)?,
            ))
        })?;
        let mut entries = Vec::new();
        for row in rows {
            let (sequence, at, plan, task, kind, request, reason, exit_code) = row?;
            let plan = id(&plan, "plan")?;
            let task = id(&task, "task")?;
            let request = || -> Result<Digest, StoreError> {
                parse(request.clone().unwrap_or_default(), "request")
            };
            let event = match kind.as_str() {
                "refused" => AuditEvent::Refused {
                    plan,
                    task,
                    reason: reason.unwrap_or_default(),
                },
                "approved" => AuditEvent::Approved {
                    plan,
                    task,
                    request: request()?,
                },
                "rejected" => AuditEvent::Rejected {
                    plan,
                    task,
                    request: request()?,
                },
                "started" => AuditEvent::Started {
                    plan,
                    task,
                    request: request()?,
                },
                "finished" => AuditEvent::Finished {
                    plan,
                    task,
                    request: request()?,
                    exit_code,
                },
                _ => return Err(corrupt("kind")),
            };
            entries.push(AuditEntry {
                sequence,
                at: parse(at, "time")?,
                event,
            });
        }
        Ok(entries)
    }
}

/// The columns of an approval, read but not checked yet.
struct ApprovalColumns([String; 6]);

fn approval_columns(row: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<ApprovalColumns> {
    Ok(ApprovalColumns([
        row.get(first)?,
        row.get(first + 1)?,
        row.get(first + 2)?,
        row.get(first + 3)?,
        row.get(first + 4)?,
        row.get(first + 5)?,
    ]))
}

impl ApprovalColumns {
    fn parse(self) -> Result<ApprovalRecord, StoreError> {
        let [plan, task, request, description, decision, decided_at] = self.0;
        Ok(ApprovalRecord {
            plan: id(&plan, "plan")?,
            task: id(&task, "task")?,
            request: parse(request, "request")?,
            decision: ApprovalDecision::parse(&decision).ok_or_else(|| corrupt("decision"))?,
            description,
            decided_at: parse(decided_at, "time")?,
        })
    }
}

fn parse<T: TryFrom<String>>(text: String, what: &str) -> Result<T, StoreError> {
    T::try_from(text).map_err(|_| corrupt(what))
}

fn id<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, StoreError> {
    text.parse().map_err(|_| corrupt(what))
}

fn corrupt(what: &str) -> StoreError {
    StoreError::Corrupt(format!("a run record has an invalid {what}"))
}
