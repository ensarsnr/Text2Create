//! Typed tools for Text2Create (#23, ADR-0028).
//!
//! Engineering programs are used only through tools: typed, declared
//! interfaces. A tool's [`ToolDescriptor`] declares its parameters, its
//! outputs, the files, programs, hosts, and hardware it may use, and its
//! [`Impact`]. The [`Registry`] holds the tools by identifier (the Project IR
//! action kind they perform) and version, and exposes their declarations.
//!
//! Nothing in this crate runs a program. [`Registry::prepare`] validates the
//! parameters against the declaration, lets the tool turn them into an
//! [`Invocation`] (one program and an argument list, never a shell command),
//! and refuses an invocation that goes beyond the tool's permissions. The
//! execution broker (#26) decides on approval and runs it.
//!
//! There is no generic tool that runs any command. This crate has no Tauri
//! dependency.

mod descriptor;
mod invocation;
mod params;
mod registry;

#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use descriptor::{
    Hardware, Impact, OutputKind, OutputSpec, PathScope, Permissions, ToolDescriptor,
};
pub use invocation::{Arg, Invocation, MAX_ARGS};
pub use params::{
    MAX_LIST_ITEMS, MAX_TEXT_BYTES, ParamError, ParamKind, ParamProblem, ParamSpec, ValidParams,
    json_schema, validate,
};
pub use registry::{
    PlanProblem, PrepareError, PreparedRun, RegistrationError, Registry, Tool, ToolError,
};
