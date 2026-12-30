//! The execution broker of Text2Create (#26, ADR-0034).
//!
//! Every tool run goes through the [`Broker`]. It runs only tasks of
//! **approved** plans, prepares each run with the tool registry (which
//! refuses parameters and runs outside the tool's declaration), and turns it
//! into a [`RunRequest`] that states exactly what would run:
//!
//! - the program, found by name in the broker's fixed search directories
//!   (never the user's `PATH`, never inside the project), with its resolved
//!   path and the SHA-256 digest of its file;
//! - the arguments, with project files as absolute paths inside the
//!   project's `files/` directory, none of them through a symbolic link;
//! - the working directory, which is the project's `files/` directory;
//! - the files, network hosts, and hardware the run uses.
//!
//! **Approval by impact** (ADR-0034, ADR-0011): approving a plan covers its
//! read-only and project-changing runs, which stay inside the project and
//! can be restored from the history. Every consequential run needs its own
//! [`Approval`] of its exact request, identified by the request's digest; a
//! rejected approval stops the task. Model output can neither approve nor
//! skip an approval: approvals are created only by the application from the
//! user's decision.
//!
//! Programs run with an empty environment except an allow-list
//! ([`ENVIRONMENT`]), so no secret of the application's environment reaches
//! them. They get no standard input. Every refusal, approval decision,
//! start, and end is reported to an [`Audit`]; [`ProjectAudit`] keeps them in
//! the project database, and a program starts only after its start was
//! recorded. The user's decisions are stored as [`ApprovalRecord`]s
//! ([`RunRequest::approval_record`]) in the project database, and each is
//! used by one run only (`OpenProject::take_approval`).
//!
//! **Limits.** There is no operating-system sandbox (a separate research
//! issue): the broker checks what a run declares and what it is given, but
//! a program that ignores its arguments could still read or write other
//! files or reach the network. Only programs of registered tools from an
//! approved plan run. [`ProgramOutput`] keeps at most [`MAX_OUTPUT_BYTES`]
//! of each output. Stored logs are #27.
//!
//! **Time limits and stopping** (#27). Each program runs in a process group
//! of its own. When it runs longer than its tool's time limit, or its run is
//! cancelled ([`Cancellation`]), the group is asked to stop and is killed
//! after [`STOP_GRACE`]; processes that it left behind in its group are
//! killed when it ends.
//!
//! Application actions (ADR-0032) are performed by the application, not
//! here; the broker prepares and checks their requests like any other.
//!
//! This crate has no Tauri dependency.

mod broker;
mod programs;
mod request;

pub use broker::{
    Approval, Audit, Broker, BrokerError, Cancellation, ENVIRONMENT, MAX_OUTPUT_BYTES,
    ProgramOutput, ProjectAudit, STOP_GRACE, Stopped,
};
pub use programs::{Program, Programs, ProgramsError};
pub use request::{Action, ApprovalNeed, ProgramRun, RunRequest};
pub use text2create_store::{ApprovalDecision, ApprovalRecord, AuditEvent};
