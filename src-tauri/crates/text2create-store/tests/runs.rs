//! Run approvals and the audit log (ADR-0034), and executions with their
//! task runs (ADR-0035), against real SQLite files.

use sha2::Digest as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use text2create_ir::change::ChangeSet;
use text2create_ir::domain::{DomainCodec, DomainRegistry};
use text2create_ir::ids::{PlanId, ProjectId, TaskId};
use text2create_ir::scalar::{Digest, Timestamp};
use text2create_ir::source::{Clock, IdGenerator, Source};
use text2create_store::{
    ApprovalDecision, ApprovalError, ApprovalRecord, AuditEvent, ExecutionError, ExecutionState,
    INTERRUPTED, OpenProject, ProjectStore, StoreError, TaskState, Transition,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "text2create-runs-test-{}-{}",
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
        time(self.0)
    }
}

struct TestIds(u128);

impl IdGenerator for TestIds {
    fn next_uuid(&mut self) -> uuid::Uuid {
        self.0 += 1;
        uuid::Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0000 + self.0)
    }
}

/// A domain with one action kind, `shop.build`.
struct Shop;

impl DomainCodec for Shop {
    fn id(&self) -> &'static str {
        "shop"
    }
    fn version(&self) -> u32 {
        1
    }
    fn action_kinds(&self) -> &'static [&'static str] {
        &["build"]
    }
}

fn time(n: u32) -> Timestamp {
    Timestamp::try_from(format!("2026-12-30T10:{:02}:{:02}.000Z", n / 60, n % 60)).unwrap()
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

    fn store(&self) -> ProjectStore {
        let registry = DomainRegistry::new().register(Shop).unwrap();
        ProjectStore::new(self.dir.0.join("projects"), Arc::new(registry))
    }

    fn apply(&mut self, project: &mut OpenProject, json: &str) {
        let changes = ChangeSet::from_json(json.as_bytes()).unwrap();
        project
            .apply(
                &Source::user_edit(),
                &changes,
                &mut self.clock,
                &mut self.ids,
            )
            .unwrap();
    }

    /// A project with a plan of two tasks, approved if `approve`.
    fn project(&mut self, approve: bool) -> (OpenProject, PlanId, [TaskId; 2]) {
        let mut project = self
            .store()
            .create(
                &Source::user_edit(),
                "Shop".to_owned().try_into().unwrap(),
                None,
                &mut self.clock,
                &mut self.ids,
            )
            .unwrap();
        self.apply(
            &mut project,
            r#"{"inputs": [], "operations": [{"op": "declare_domain", "domain": "shop"},
            {"op": "add_plan", "goal": "Build", "tasks": [
                {"title": "Build", "action": "shop.build", "depends_on": [], "inputs": [],
                 "expected_outputs": [], "addresses": []},
                {"title": "Build again", "action": "shop.build", "depends_on": [], "inputs": [],
                 "expected_outputs": [], "addresses": []}]}]}"#,
        );
        let plan = &project.project().document().plans[0];
        let (id, tasks) = (plan.id, [plan.tasks[0].id, plan.tasks[1].id]);
        if approve {
            self.apply(
                &mut project,
                &format!(
                    r#"{{"inputs": [], "operations": [{{"op": "decide_plan", "plan": {{"id": "{id}"}}, "decision": "approve"}}]}}"#
                ),
            );
        }
        (project, id, tasks)
    }
}

fn digest(text: &str) -> Digest {
    let hash = sha2::Sha256::digest(text.as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    Digest::try_from(format!("sha256:{hex}")).unwrap()
}

fn record(
    plan: PlanId,
    task: TaskId,
    description: &str,
    decision: ApprovalDecision,
) -> ApprovalRecord {
    ApprovalRecord {
        plan,
        task,
        request: digest(description),
        description: description.to_owned(),
        decision,
        decided_at: time(100),
    }
}

fn approval_error(result: Result<(), StoreError>) -> ApprovalError {
    match result {
        Err(StoreError::Approval(error)) => error,
        other => panic!("expected an approval error, got {other:?}"),
    }
}

fn reopen(env: &Env, project: OpenProject) -> OpenProject {
    let id: ProjectId = project.id();
    project.close().unwrap();
    env.store().open(id).unwrap()
}

#[test]
fn an_approval_is_used_once_and_kept_after_a_restart() {
    let mut env = Env::new();
    let (mut project, plan, [task, _]) = env.project(true);
    let approved = record(
        plan,
        task,
        r#"{"program":"/bin/flash"}"#,
        ApprovalDecision::Approved,
    );
    project.record_approval(&approved).unwrap();
    // A second decision about the same request waits for the first to be used.
    assert_eq!(
        approval_error(project.record_approval(&approved)),
        ApprovalError::AlreadyDecided
    );

    let mut project = reopen(&env, project);
    assert_eq!(project.approvals().unwrap()[0].used_at, None);
    let taken = project
        .take_approval(&approved.request, &time(101))
        .unwrap();
    assert_eq!(taken.as_ref(), Some(&approved));
    // It cannot be used again.
    assert_eq!(
        project
            .take_approval(&approved.request, &time(102))
            .unwrap(),
        None
    );
    let stored = project.approvals().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].record, approved);
    assert_eq!(stored[0].used_at, Some(time(101)));

    // A new run of the same request needs a new decision, which may differ.
    let rejected = ApprovalRecord {
        decision: ApprovalDecision::Rejected,
        decided_at: time(103),
        ..approved.clone()
    };
    project.record_approval(&rejected).unwrap();
    assert_eq!(
        project
            .take_approval(&approved.request, &time(104))
            .unwrap(),
        Some(rejected)
    );
    assert_eq!(project.approvals().unwrap().len(), 2);
}

#[test]
fn approvals_must_match_their_request_and_an_active_task_of_an_approved_plan() {
    let mut env = Env::new();
    let (mut project, plan, [task, other]) = env.project(true);

    let mut mismatched = record(plan, task, "{}", ApprovalDecision::Approved);
    mismatched.description = r#"{"program":"/bin/other"}"#.to_owned();
    assert_eq!(
        approval_error(project.record_approval(&mismatched)),
        ApprovalError::DigestMismatch
    );

    let (_, unknown_plan, [unknown_task, _]) = env.project(true);
    for (plan, task) in [(plan, unknown_task), (unknown_plan, task)] {
        assert_eq!(
            approval_error(project.record_approval(&record(
                plan,
                task,
                "{}",
                ApprovalDecision::Approved
            ))),
            ApprovalError::UnknownTask { plan, task }
        );
    }

    // A skipped task is not active.
    env.apply(
        &mut project,
        &format!(
            r#"{{"inputs": [], "operations": [{{"op": "set_task_disposition", "task": {{"id": "{other}"}}, "disposition": "skip"}}]}}"#
        ),
    );
    assert_eq!(
        approval_error(project.record_approval(&record(
            plan,
            other,
            "{}",
            ApprovalDecision::Approved
        ))),
        ApprovalError::UnknownTask { plan, task: other }
    );

    let (mut draft, draft_plan, [draft_task, _]) = env.project(false);
    assert_eq!(
        approval_error(draft.record_approval(&record(
            draft_plan,
            draft_task,
            "{}",
            ApprovalDecision::Approved
        ))),
        ApprovalError::PlanNotApproved(draft_plan)
    );
    assert!(project.approvals().unwrap().is_empty());
    assert!(draft.approvals().unwrap().is_empty());
}

#[test]
fn the_audit_log_keeps_every_event_in_order() {
    let mut env = Env::new();
    let (project, plan, [task, _]) = env.project(true);
    let request = digest("{}");
    let events = [
        AuditEvent::Refused {
            plan,
            task,
            reason: "the plan is not approved".to_owned(),
        },
        AuditEvent::Approved {
            plan,
            task,
            request: request.clone(),
        },
        AuditEvent::Rejected {
            plan,
            task,
            request: request.clone(),
        },
        AuditEvent::Started {
            plan,
            task,
            request: request.clone(),
        },
        AuditEvent::Finished {
            plan,
            task,
            request: request.clone(),
            exit_code: Some(3),
        },
        AuditEvent::Finished {
            plan,
            task,
            request,
            exit_code: None,
        },
    ];
    for (n, event) in events.iter().enumerate() {
        project.record_audit(&time(n as u32), event).unwrap();
    }

    let project = reopen(&env, project);
    let log = project.audit_log().unwrap();
    assert_eq!(
        log.iter().map(|e| e.event.clone()).collect::<Vec<_>>(),
        events
    );
    assert!(log.windows(2).all(|w| w[0].sequence < w[1].sequence));
    assert_eq!(log[4].at, time(4));
    assert!(
        log.iter()
            .all(|e| e.event.plan() == plan && e.event.task() == task)
    );
}

fn execution_error<T: std::fmt::Debug>(result: Result<T, StoreError>) -> ExecutionError {
    match result {
        Err(StoreError::Execution(error)) => error,
        other => panic!("expected an execution error, got {other:?}"),
    }
}

#[test]
fn an_execution_starts_with_a_run_per_task_and_one_execution_at_a_time() {
    let mut env = Env::new();
    let (mut draft, draft_plan, _) = env.project(false);
    assert_eq!(
        execution_error(draft.start_execution(draft_plan, &time(1), &mut env.ids)),
        ExecutionError::PlanNotApproved(draft_plan)
    );

    let (mut project, plan, [first, second]) = env.project(true);
    env.apply(
        &mut project,
        &format!(
            r#"{{"inputs": [], "operations": [{{"op": "set_task_disposition", "task": {{"id": "{second}"}}, "disposition": "skip"}}]}}"#
        ),
    );
    let execution = project
        .start_execution(plan, &time(2), &mut env.ids)
        .unwrap();
    assert_eq!(execution.state, ExecutionState::Running);
    assert_eq!(
        execution
            .tasks
            .iter()
            .map(|t| (t.task, t.attempt, t.state.name()))
            .collect::<Vec<_>>(),
        [(first, 1, "pending"), (second, 1, "skipped")]
    );
    assert_eq!(
        execution_error(project.start_execution(plan, &time(3), &mut env.ids)),
        ExecutionError::AnotherExecution
    );
    assert_eq!(project.current_execution().unwrap(), Some(execution));
}

#[test]
fn task_runs_follow_the_state_machine_and_survive_a_restart() {
    let mut env = Env::new();
    let (mut project, plan, [first, second]) = env.project(true);
    let id = project
        .start_execution(plan, &time(1), &mut env.ids)
        .unwrap()
        .id;
    let request = digest("{}");
    project
        .transition_task(
            id,
            first,
            Transition::AwaitApproval {
                request: request.clone(),
            },
            &time(2),
        )
        .unwrap();
    // Only the request that waited may start.
    assert!(matches!(
        execution_error(project.transition_task(
            id,
            first,
            Transition::Start {
                request: digest("other")
            },
            &time(3)
        )),
        ExecutionError::InvalidTransition { .. }
    ));
    // A paused execution starts no task, but the state of others still changes.
    project.pause_execution(id, &time(3)).unwrap();
    assert_eq!(
        execution_error(project.transition_task(
            id,
            first,
            Transition::Start {
                request: request.clone()
            },
            &time(4)
        )),
        ExecutionError::Paused
    );
    project
        .transition_task(
            id,
            second,
            Transition::Cancel {
                reason: "Not needed.".to_owned(),
            },
            &time(4),
        )
        .unwrap();
    assert_eq!(
        execution_error(project.pause_execution(id, &time(5))),
        ExecutionError::AlreadyInState("paused")
    );
    project.resume_execution(id, &time(5)).unwrap();
    project
        .transition_task(
            id,
            first,
            Transition::Start {
                request: request.clone(),
            },
            &time(6),
        )
        .unwrap();

    let mut project = reopen(&env, project);
    let execution = project.current_execution().unwrap().unwrap();
    assert_eq!(
        execution.task(first).unwrap().state,
        TaskState::Running {
            request: request.clone()
        }
    );
    assert_eq!(execution.updated_at, time(6));
    // The execution cannot finish while a task has not ended.
    assert_eq!(
        execution_error(project.finish_execution(id, &time(7))),
        ExecutionError::Unfinished(first)
    );
    project
        .transition_task(id, first, Transition::Succeed, &time(7))
        .unwrap();
    project.finish_execution(id, &time(8)).unwrap();
    assert_eq!(project.current_execution().unwrap(), None);
    let finished = project.execution(id).unwrap();
    assert_eq!(finished.state, ExecutionState::Finished);
    assert_eq!(
        finished.task(first).unwrap().state,
        TaskState::Succeeded { request }
    );
    // Nothing changes after the end, and a new execution can start.
    assert_eq!(
        execution_error(project.retry_task(id, second, &time(9), &mut env.ids)),
        ExecutionError::Finished
    );
    assert!(
        project
            .start_execution(plan, &time(9), &mut env.ids)
            .is_ok()
    );
}

#[test]
fn an_interrupted_run_fails_after_a_restart_and_can_be_retried() {
    let mut env = Env::new();
    let (mut project, plan, [first, second]) = env.project(true);
    let id = project
        .start_execution(plan, &time(1), &mut env.ids)
        .unwrap()
        .id;
    let request = digest("{}");
    project
        .transition_task(
            id,
            first,
            Transition::Start {
                request: request.clone(),
            },
            &time(2),
        )
        .unwrap();
    // The application stops while the task runs.
    let mut project = reopen(&env, project);

    let recovered = project.recover_interrupted_runs(&time(3)).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(
        recovered[0].state,
        TaskState::Failed {
            reason: INTERRUPTED.to_owned(),
            request: Some(request)
        }
    );
    assert!(
        project
            .recover_interrupted_runs(&time(4))
            .unwrap()
            .is_empty()
    );

    assert_eq!(
        execution_error(project.retry_task(id, second, &time(4), &mut env.ids)),
        ExecutionError::NotRetryable(second)
    );
    let first_attempt = project
        .current_execution()
        .unwrap()
        .unwrap()
        .task(first)
        .unwrap()
        .id;
    let retried = project
        .retry_task(id, first, &time(5), &mut env.ids)
        .unwrap();
    assert_eq!((retried.attempt, retried.state), (2, TaskState::Pending));
    assert_ne!(retried.id, first_attempt);
    let execution = project.current_execution().unwrap().unwrap();
    assert_eq!(execution.task(first).unwrap().attempt, 2);
    // The tasks stay in the plan's order.
    assert_eq!(
        execution.tasks.iter().map(|t| t.task).collect::<Vec<_>>(),
        [first, second]
    );
}
