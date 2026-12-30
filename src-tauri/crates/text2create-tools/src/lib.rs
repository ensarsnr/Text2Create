//! Typed tools for Text2Create (#23, ADR-0028).
//!
//! Engineering programs are used only through tools: typed, declared
//! interfaces. Steps that Text2Create performs itself, such as generating
//! firmware with the AI model, are tools too: application actions
//! (ADR-0032). A tool's [`ToolDescriptor`] declares who performs it, its
//! parameters, its outputs, the files, programs, hosts, hardware, and AI
//! model use it may need, and its [`Impact`]. The [`Registry`] holds the tools by identifier (the Project IR
//! action kind they perform) and version, and exposes their declarations.
//!
//! Nothing in this crate runs anything. [`Registry::prepare`] validates the
//! parameters against the declaration, lets the tool turn them into a
//! [`Run`]: an [`Invocation`] (one program and an argument list, never a
//! shell command) or an [`AppRun`] (the files an application step touches
//! and whether it uses the AI model), and refuses a run that goes beyond
//! the tool's declaration. The execution broker (#26) decides on approval
//! and runs it.
//!
//! There is no generic tool that runs any command. This crate has no Tauri
//! dependency.

pub mod builtin;
mod descriptor;
mod invocation;
mod params;
mod registry;

#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use descriptor::{
    Hardware, Impact, MAX_TIME_LIMIT, MIN_TIME_LIMIT, OutputKind, OutputSpec, PathScope, Performer,
    Permissions, ToolDescriptor,
};
pub use invocation::{AppRun, Arg, Invocation, MAX_ARGS, Run};
pub use params::{
    MAX_LIST_ITEMS, MAX_TEXT_BYTES, ParamError, ParamKind, ParamProblem, ParamSpec, ValidParams,
    json_schema, validate,
};
pub use registry::{
    PlanProblem, PrepareError, PreparedRun, RegistrationError, Registry, Tool, ToolError,
};
