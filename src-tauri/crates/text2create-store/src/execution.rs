//! Executions of plans and the state machine of their task runs (#25,
//! ADR-0035).
//!
//! An [`Execution`] runs one approved plan. It has one [`TaskRun`] per task
//! of the plan, and a new attempt of a task is a new task run. Task runs are
//! stored in the project database, outside the Project IR (ADR-0008), and
//! their state changes only through [`Transition`]s that
//! [`TaskState::after`] accepts, so no stored task run can be in a state
//! that its history could not reach:
//!
//! | From | Transition | To |
//! | --- | --- | --- |
//! | `pending` | await approval | `waiting_for_approval` |
//! | `pending` | start | `running` |
//! | `waiting_for_approval` | start (the same request) | `running` |
//! | `running` | succeed | `succeeded` |
//! | `pending`, `waiting_for_approval`, `running` | fail | `failed` |
//! | `pending`, `waiting_for_approval` | cancel | `cancelled` |
//!
//! A failed or cancelled task can be retried, which adds a new, pending
//! attempt ([`OpenProject::retry_task`]). Tasks that the plan skips or
//! cancels start as `skipped` and never run.
//!
//! A running task cannot be cancelled yet: stopping a program is #27. A task
//! that was running when Text2Create stopped is marked as failed by
//! [`OpenProject::recover_interrupted_runs`], since nothing tells whether it
//! completed; it can be retried. At most one execution of a project is
//! unfinished at a time, and only a running (not paused) execution starts
//! tasks.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use text2create_ir::ids::{PlanId, TaskId, TaskRunId};
use text2create_ir::model::{PlanStatus, TaskDisposition};
use text2create_ir::scalar::{Digest, Timestamp};
use text2create_ir::source::IdGenerator;

use crate::{OpenProject, StoreError};

/// The reason of a task run that was running when Text2Create stopped.
pub const INTERRUPTED: &str =
    "Text2Create stopped while the task was running, so it is not known whether it completed";

/// The identifier of an execution in the project database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExecutionId(pub i64);

/// Whether an execution starts tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExecutionState {
    /// Tasks start when they are ready.
    Running,
    /// No task starts; tasks that are running end normally.
    Paused,
    /// Every task run has ended. Nothing changes any more.
    Finished,
}

impl ExecutionState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Finished => "finished",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "running" => Self::Running,
            "paused" => Self::Paused,
            "finished" => Self::Finished,
            _ => return None,
        })
    }
}

/// The state of a task run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Not started; it starts when its dependencies have succeeded.
    Pending,
    /// The run needs the user's approval of the request.
    WaitingForApproval { request: Digest },
    /// The run of the request has started.
    Running { request: Digest },
    /// The run of the request completed successfully.
    Succeeded { request: Digest },
    /// The run failed or was refused, with the request if one was made.
    Failed {
        reason: String,
        request: Option<Digest>,
    },
    /// The run was cancelled or its approval rejected before it started.
    Cancelled { reason: String },
    /// The plan skips or cancels the task, so it never runs.
    Skipped { reason: String },
}

/// A change of a task run's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transition {
    /// `pending` → `waiting_for_approval`.
    AwaitApproval { request: Digest },
    /// `pending` → `running`, or `waiting_for_approval` → `running` for the
    /// request that was waiting.
    Start { request: Digest },
    /// `running` → `succeeded`.
    Succeed,
    /// `pending`, `waiting_for_approval`, or `running` → `failed`.
    Fail { reason: String },
    /// `pending` or `waiting_for_approval` → `cancelled`.
    Cancel { reason: String },
}

impl Transition {
    fn name(&self) -> &'static str {
        match self {
            Self::AwaitApproval { .. } => "await approval",
            Self::Start { .. } => "start",
            Self::Succeed => "succeed",
            Self::Fail { .. } => "fail",
            Self::Cancel { .. } => "cancel",
        }
    }
}

impl TaskState {
    /// The name of the state, as stored.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::WaitingForApproval { .. } => "waiting_for_approval",
            Self::Running { .. } => "running",
            Self::Succeeded { .. } => "succeeded",
            Self::Failed { .. } => "failed",
            Self::Cancelled { .. } => "cancelled",
            Self::Skipped { .. } => "skipped",
        }
    }

    /// Whether the run has ended: succeeded, failed, cancelled, or skipped.
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Succeeded { .. }
                | Self::Failed { .. }
                | Self::Cancelled { .. }
                | Self::Skipped { .. }
        )
    }

    /// Whether a new attempt of the task can be made.
    pub fn can_retry(&self) -> bool {
        matches!(self, Self::Failed { .. } | Self::Cancelled { .. })
    }

    /// The state after `transition`, or why the transition is not allowed.
    pub fn after(&self, transition: Transition) -> Result<TaskState, ExecutionError> {
        let invalid = || ExecutionError::InvalidTransition {
            from: self.name(),
            transition: transition.name(),
        };
        Ok(match (self, &transition) {
            (Self::Pending, Transition::AwaitApproval { request }) => Self::WaitingForApproval {
                request: request.clone(),
            },
            (Self::Pending, Transition::Start { request }) => Self::Running {
                request: request.clone(),
            },
            (Self::WaitingForApproval { request: waiting }, Transition::Start { request })
                if waiting == request =>
            {
                Self::Running {
                    request: request.clone(),
                }
            }
            (Self::Running { request }, Transition::Succeed) => Self::Succeeded {
                request: request.clone(),
            },
            (Self::Pending, Transition::Fail { reason }) => Self::Failed {
                reason: reason.clone(),
                request: None,
            },
            (
                Self::WaitingForApproval { request } | Self::Running { request },
                Transition::Fail { reason },
            ) => Self::Failed {
                reason: reason.clone(),
                request: Some(request.clone()),
            },
            (Self::Pending | Self::WaitingForApproval { .. }, Transition::Cancel { reason }) => {
                Self::Cancelled {
                    reason: reason.clone(),
                }
            }
            _ => return Err(invalid()),
        })
    }

    /// The columns `state`, `request`, and `reason`.
    fn columns(&self) -> (&'static str, Option<&str>, Option<&str>) {
        let name = self.name();
        match self {
            Self::Pending => (name, None, None),
            Self::WaitingForApproval { request }
            | Self::Running { request }
            | Self::Succeeded { request } => (name, Some(request.as_str()), None),
            Self::Failed { reason, request } => {
                (name, request.as_ref().map(Digest::as_str), Some(reason))
            }
            Self::Cancelled { reason } | Self::Skipped { reason } => (name, None, Some(reason)),
        }
    }

    fn from_columns(
        state: &str,
        request: Option<String>,
        reason: Option<String>,
    ) -> Result<Self, StoreError> {
        let request = request
            .map(|r| Digest::try_from(r).map_err(|_| corrupt("request")))
            .transpose()?;
        fn required<T>(value: Option<T>) -> Result<T, StoreError> {
            value.ok_or_else(|| corrupt("state"))
        }
        Ok(match state {
            "pending" => Self::Pending,
            "waiting_for_approval" => Self::WaitingForApproval {
                request: required(request)?,
            },
            "running" => Self::Running {
                request: required(request)?,
            },
            "succeeded" => Self::Succeeded {
                request: required(request)?,
            },
            "failed" => Self::Failed {
                reason: required(reason)?,
                request,
            },
            "cancelled" => Self::Cancelled {
                reason: required(reason)?,
            },
            "skipped" => Self::Skipped {
                reason: required(reason)?,
            },
            _ => return Err(corrupt("state")),
        })
    }
}

/// The latest attempt of a task in an execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRun {
    pub id: TaskRunId,
    pub task: TaskId,
    /// 1 for the first attempt, increasing with every retry.
    pub attempt: u32,
    pub state: TaskState,
    pub updated_at: Timestamp,
}

/// An execution of a plan, with the latest attempt of each task in the
/// plan's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Execution {
    pub id: ExecutionId,
    pub plan: PlanId,
    pub state: ExecutionState,
    pub started_at: Timestamp,
    pub updated_at: Timestamp,
    pub tasks: Vec<TaskRun>,
}

impl Execution {
    /// The latest attempt of `task`.
    pub fn task(&self, task: TaskId) -> Option<&TaskRun> {
        self.tasks.iter().find(|t| t.task == task)
    }
}

/// Why an execution or a task run did not change. Nothing was stored.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ExecutionError {
    #[error("the plan {0} is not an approved plan of the project")]
    PlanNotApproved(PlanId),
    #[error("another execution of this project has not finished")]
    AnotherExecution,
    #[error("the execution does not exist")]
    UnknownExecution,
    #[error("the execution has finished")]
    Finished,
    #[error("the execution is paused; no task starts until it is resumed")]
    Paused,
    #[error("the task {0} is not a task of the execution")]
    UnknownTask(TaskId),
    #[error("a task run cannot {transition} when it is {from}")]
    InvalidTransition {
        from: &'static str,
        transition: &'static str,
    },
    #[error("the execution is already {0}")]
    AlreadyInState(&'static str),
    #[error("the task {0} has not failed or been cancelled, so it cannot be retried")]
    NotRetryable(TaskId),
    #[error("the task {0} has not ended, so the execution cannot finish")]
    Unfinished(TaskId),
}

impl OpenProject {
    /// Starts an execution of the approved plan `plan`: one pending task
    /// run per active task, and a skipped one per task the plan skips or
    /// cancels. Refused while another execution has not finished.
    pub fn start_execution(
        &mut self,
        plan: PlanId,
        at: &Timestamp,
        ids: &mut dyn IdGenerator,
    ) -> Result<Execution, StoreError> {
        let found = self
            .project
            .document()
            .plans
            .iter()
            .find(|p| p.id == plan)
            .filter(|p| matches!(p.status, PlanStatus::Approved { .. }))
            .ok_or(ExecutionError::PlanNotApproved(plan))?;
        let tasks: Vec<(TaskId, TaskState)> = found
            .tasks
            .iter()
            .map(|task| {
                let state = match task.disposition {
                    TaskDisposition::Active {} => TaskState::Pending,
                    TaskDisposition::Skipped { .. } => TaskState::Skipped {
                        reason: "The plan skips this task.".to_owned(),
                    },
                    TaskDisposition::Cancelled { .. } => TaskState::Skipped {
                        reason: "The plan cancels this task.".to_owned(),
                    },
                };
                (task.id, state)
            })
            .collect();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if unfinished_execution(&transaction)?.is_some() {
            return Err(ExecutionError::AnotherExecution.into());
        }
        transaction.execute(
            "INSERT INTO executions (plan, state, started_at, updated_at) VALUES (?1, 'running', ?2, ?2)",
            params![plan.to_string(), at.as_str()],
        )?;
        let execution = ExecutionId(transaction.last_insert_rowid());
        for (position, (task, state)) in tasks.iter().enumerate() {
            insert_run(
                &transaction,
                execution,
                TaskRunId::from_uuid(ids.next_uuid()),
                *task,
                position,
                1,
                state,
                at,
            )?;
        }
        let execution = read_execution(&transaction, execution)?;
        transaction.commit()?;
        Ok(execution)
    }

    /// The execution that has not finished, if there is one.
    pub fn current_execution(&self) -> Result<Option<Execution>, StoreError> {
        match unfinished_execution(&self.connection)? {
            Some(id) => read_execution(&self.connection, id).map(Some),
            None => Ok(None),
        }
    }

    /// The execution `id`, finished or not.
    pub fn execution(&self, id: ExecutionId) -> Result<Execution, StoreError> {
        read_execution(&self.connection, id)
    }

    /// Changes the state of the latest attempt of `task` in the execution
    /// `execution` with `transition`. The execution must not have finished,
    /// and a task starts only while it is running.
    pub fn transition_task(
        &mut self,
        execution: ExecutionId,
        task: TaskId,
        transition: Transition,
        at: &Timestamp,
    ) -> Result<TaskRun, StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = execution_state(&transaction, execution)?;
        match state {
            ExecutionState::Finished => return Err(ExecutionError::Finished.into()),
            ExecutionState::Paused if matches!(transition, Transition::Start { .. }) => {
                return Err(ExecutionError::Paused.into());
            }
            _ => {}
        }
        let run = latest_run(&transaction, execution, task)?;
        let next = run.state.after(transition)?;
        let (name, request, reason) = next.columns();
        transaction.execute(
            "UPDATE task_runs SET state = ?1, request = ?2, reason = ?3, updated_at = ?4 WHERE id = ?5",
            params![name, request, reason, at.as_str(), run.id.to_string()],
        )?;
        touch(&transaction, execution, at)?;
        transaction.commit()?;
        Ok(TaskRun {
            state: next,
            updated_at: at.clone(),
            ..run
        })
    }

    /// Makes a new, pending attempt of `task`, whose latest attempt failed or
    /// was cancelled. The execution must not have finished.
    pub fn retry_task(
        &mut self,
        execution: ExecutionId,
        task: TaskId,
        at: &Timestamp,
        ids: &mut dyn IdGenerator,
    ) -> Result<TaskRun, StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if execution_state(&transaction, execution)? == ExecutionState::Finished {
            return Err(ExecutionError::Finished.into());
        }
        let run = latest_run(&transaction, execution, task)?;
        if !run.state.can_retry() {
            return Err(ExecutionError::NotRetryable(task).into());
        }
        let position: i64 = transaction.query_row(
            "SELECT position FROM task_runs WHERE id = ?1",
            [run.id.to_string()],
            |r| r.get(0),
        )?;
        let id = TaskRunId::from_uuid(ids.next_uuid());
        let attempt = run.attempt + 1;
        insert_run(
            &transaction,
            execution,
            id,
            task,
            position as usize,
            attempt,
            &TaskState::Pending,
            at,
        )?;
        touch(&transaction, execution, at)?;
        transaction.commit()?;
        Ok(TaskRun {
            id,
            task,
            attempt,
            state: TaskState::Pending,
            updated_at: at.clone(),
        })
    }

    /// Pauses a running execution: no task starts until it is resumed.
    pub fn pause_execution(
        &mut self,
        execution: ExecutionId,
        at: &Timestamp,
    ) -> Result<(), StoreError> {
        self.change_execution_state(execution, ExecutionState::Paused, at)
    }

    /// Resumes a paused execution.
    pub fn resume_execution(
        &mut self,
        execution: ExecutionId,
        at: &Timestamp,
    ) -> Result<(), StoreError> {
        self.change_execution_state(execution, ExecutionState::Running, at)
    }

    fn change_execution_state(
        &mut self,
        execution: ExecutionId,
        state: ExecutionState,
        at: &Timestamp,
    ) -> Result<(), StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = execution_state(&transaction, execution)?;
        if current == ExecutionState::Finished {
            return Err(ExecutionError::Finished.into());
        }
        if current == state {
            return Err(ExecutionError::AlreadyInState(state.as_str()).into());
        }
        set_state(&transaction, execution, state, at)?;
        transaction.commit()?;
        Ok(())
    }

    /// Finishes the execution. Every latest attempt must have ended.
    pub fn finish_execution(
        &mut self,
        execution: ExecutionId,
        at: &Timestamp,
    ) -> Result<(), StoreError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if execution_state(&transaction, execution)? == ExecutionState::Finished {
            return Err(ExecutionError::Finished.into());
        }
        let found = read_execution(&transaction, execution)?;
        if let Some(open) = found.tasks.iter().find(|t| !t.state.is_final()) {
            return Err(ExecutionError::Unfinished(open.task).into());
        }
        set_state(&transaction, execution, ExecutionState::Finished, at)?;
        transaction.commit()?;
        Ok(())
    }

    /// Marks every task run that is still running as failed with the
    /// reason [`INTERRUPTED`], and returns them. A run is running in the
    /// database only while this application runs it, so after a restart
    /// such a run was interrupted. Call it when a project is opened.
    pub fn recover_interrupted_runs(&mut self, at: &Timestamp) -> Result<Vec<TaskRun>, StoreError> {
        let Some(execution) = unfinished_execution(&self.connection)? else {
            return Ok(Vec::new());
        };
        let running: Vec<TaskId> = read_execution(&self.connection, execution)?
            .tasks
            .into_iter()
            .filter(|t| matches!(t.state, TaskState::Running { .. }))
            .map(|t| t.task)
            .collect();
        let mut recovered = Vec::new();
        for task in running {
            recovered.push(self.transition_task(
                execution,
                task,
                Transition::Fail {
                    reason: INTERRUPTED.to_owned(),
                },
                at,
            )?);
        }
        Ok(recovered)
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_run(
    transaction: &Transaction<'_>,
    execution: ExecutionId,
    id: TaskRunId,
    task: TaskId,
    position: usize,
    attempt: u32,
    state: &TaskState,
    at: &Timestamp,
) -> Result<(), StoreError> {
    let (name, request, reason) = state.columns();
    transaction.execute(
        "INSERT INTO task_runs (id, execution, task, position, attempt, state, request, reason, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id.to_string(),
            execution.0,
            task.to_string(),
            position as i64,
            attempt,
            name,
            request,
            reason,
            at.as_str()
        ],
    )?;
    Ok(())
}

fn unfinished_execution(
    connection: &rusqlite::Connection,
) -> Result<Option<ExecutionId>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT id FROM executions WHERE state != 'finished'",
            [],
            |r| r.get(0),
        )
        .optional()?
        .map(ExecutionId))
}

fn execution_state(
    connection: &rusqlite::Connection,
    execution: ExecutionId,
) -> Result<ExecutionState, StoreError> {
    let state: Option<String> = connection
        .query_row(
            "SELECT state FROM executions WHERE id = ?1",
            [execution.0],
            |r| r.get(0),
        )
        .optional()?;
    let state = state.ok_or(ExecutionError::UnknownExecution)?;
    ExecutionState::parse(&state).ok_or_else(|| corrupt("execution state"))
}

fn set_state(
    transaction: &Transaction<'_>,
    execution: ExecutionId,
    state: ExecutionState,
    at: &Timestamp,
) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE executions SET state = ?1, updated_at = ?2 WHERE id = ?3",
        params![state.as_str(), at.as_str(), execution.0],
    )?;
    Ok(())
}

fn touch(
    transaction: &Transaction<'_>,
    execution: ExecutionId,
    at: &Timestamp,
) -> Result<(), StoreError> {
    transaction.execute(
        "UPDATE executions SET updated_at = ?1 WHERE id = ?2",
        params![at.as_str(), execution.0],
    )?;
    Ok(())
}

fn latest_run(
    connection: &rusqlite::Connection,
    execution: ExecutionId,
    task: TaskId,
) -> Result<TaskRun, StoreError> {
    read_execution(connection, execution)?
        .tasks
        .into_iter()
        .find(|t| t.task == task)
        .ok_or_else(|| ExecutionError::UnknownTask(task).into())
}

fn read_execution(
    connection: &rusqlite::Connection,
    execution: ExecutionId,
) -> Result<Execution, StoreError> {
    let row = connection
        .query_row(
            "SELECT plan, state, started_at, updated_at FROM executions WHERE id = ?1",
            [execution.0],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let (plan, state, started_at, updated_at) = row.ok_or(ExecutionError::UnknownExecution)?;
    // The latest attempt of each task, in the plan's order.
    let mut statement = connection.prepare(
        "SELECT id, task, attempt, state, request, reason, updated_at FROM task_runs AS r
         WHERE execution = ?1
           AND attempt = (SELECT max(attempt) FROM task_runs WHERE execution = r.execution AND task = r.task)
         ORDER BY position",
    )?;
    let rows = statement.query_map([execution.0], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, u32>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, String>(6)?,
        ))
    })?;
    let mut tasks = Vec::new();
    for row in rows {
        let (id, task, attempt, state, request, reason, updated_at) = row?;
        tasks.push(TaskRun {
            id: id.parse().map_err(|_| corrupt("task run"))?,
            task: task.parse().map_err(|_| corrupt("task"))?,
            attempt,
            state: TaskState::from_columns(&state, request, reason)?,
            updated_at: timestamp(updated_at)?,
        });
    }
    Ok(Execution {
        id: execution,
        plan: plan.parse().map_err(|_| corrupt("plan"))?,
        state: ExecutionState::parse(&state).ok_or_else(|| corrupt("execution state"))?,
        started_at: timestamp(started_at)?,
        updated_at: timestamp(updated_at)?,
        tasks,
    })
}

fn timestamp(text: String) -> Result<Timestamp, StoreError> {
    Timestamp::try_from(text).map_err(|_| corrupt("time"))
}

fn corrupt(what: &str) -> StoreError {
    StoreError::Corrupt(format!("an execution record has an invalid {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(c: char) -> Digest {
        Digest::try_from(format!("sha256:{}", c.to_string().repeat(64))).unwrap()
    }

    fn states() -> Vec<TaskState> {
        let reason = "r".to_owned();
        vec![
            TaskState::Pending,
            TaskState::WaitingForApproval {
                request: digest('a'),
            },
            TaskState::Running {
                request: digest('a'),
            },
            TaskState::Succeeded {
                request: digest('a'),
            },
            TaskState::Failed {
                reason: reason.clone(),
                request: None,
            },
            TaskState::Cancelled {
                reason: reason.clone(),
            },
            TaskState::Skipped { reason },
        ]
    }

    fn transitions() -> Vec<Transition> {
        vec![
            Transition::AwaitApproval {
                request: digest('a'),
            },
            Transition::Start {
                request: digest('a'),
            },
            Transition::Start {
                request: digest('b'),
            },
            Transition::Succeed,
            Transition::Fail {
                reason: "f".to_owned(),
            },
            Transition::Cancel {
                reason: "c".to_owned(),
            },
        ]
    }

    /// Every pair of a state and a transition, with the expected result.
    #[test]
    fn the_state_machine_allows_exactly_the_documented_transitions() {
        let expected: &[(&str, &str, Option<&str>)] = &[
            ("pending", "await approval", Some("waiting_for_approval")),
            ("pending", "start a", Some("running")),
            ("pending", "start b", Some("running")),
            ("pending", "fail", Some("failed")),
            ("pending", "cancel", Some("cancelled")),
            ("waiting_for_approval", "start a", Some("running")),
            ("waiting_for_approval", "fail", Some("failed")),
            ("waiting_for_approval", "cancel", Some("cancelled")),
            ("running", "succeed", Some("succeeded")),
            ("running", "fail", Some("failed")),
        ];
        let label = |t: &Transition| match t {
            Transition::Start { request } if *request == digest('a') => "start a",
            Transition::Start { .. } => "start b",
            other => other.name(),
        };
        let mut allowed = 0;
        for state in states() {
            for transition in transitions() {
                let name = label(&transition);
                let result = state.after(transition.clone());
                let want = expected
                    .iter()
                    .find(|(s, t, _)| *s == state.name() && *t == name)
                    .and_then(|(_, _, to)| *to);
                match (result, want) {
                    (Ok(next), Some(to)) => {
                        assert_eq!(next.name(), to, "{} {name}", state.name());
                        allowed += 1;
                    }
                    (Err(ExecutionError::InvalidTransition { from, transition }), None) => {
                        assert_eq!((from, transition), (state.name(), transition_name(name)));
                    }
                    (result, want) => {
                        panic!("{} {name}: {result:?}, expected {want:?}", state.name())
                    }
                }
            }
        }
        assert_eq!(allowed, expected.len());
    }

    fn transition_name(label: &str) -> &str {
        label.strip_prefix("start ").map_or(label, |_| "start")
    }

    #[test]
    fn transitions_keep_the_request_and_the_reason() {
        let waiting = TaskState::Pending
            .after(Transition::AwaitApproval {
                request: digest('a'),
            })
            .unwrap();
        assert_eq!(
            waiting
                .after(Transition::Fail {
                    reason: "changed".to_owned()
                })
                .unwrap(),
            TaskState::Failed {
                reason: "changed".to_owned(),
                request: Some(digest('a'))
            }
        );
        let running = waiting
            .after(Transition::Start {
                request: digest('a'),
            })
            .unwrap();
        assert_eq!(
            running.after(Transition::Succeed).unwrap(),
            TaskState::Succeeded {
                request: digest('a')
            }
        );
    }

    #[test]
    fn states_survive_their_columns() {
        for state in states() {
            let (name, request, reason) = state.columns();
            let read = TaskState::from_columns(
                name,
                request.map(str::to_owned),
                reason.map(str::to_owned),
            )
            .unwrap();
            assert_eq!(read, state);
        }
        assert!(TaskState::from_columns("running", None, None).is_err());
        assert!(TaskState::from_columns("other", None, None).is_err());
    }
}
