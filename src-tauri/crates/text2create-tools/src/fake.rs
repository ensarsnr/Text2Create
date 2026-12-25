//! A configurable fake tool, for tests of the registry and its callers. It
//! never runs anything either.

use std::sync::Arc;

use crate::descriptor::ToolDescriptor;
use crate::invocation::{AppRun, Invocation, Run};
use crate::params::ValidParams;
use crate::registry::{Tool, ToolError};

type Prepare = dyn Fn(&ValidParams) -> Result<Run, ToolError> + Send + Sync;

/// A tool with a given declaration whose runs come from a function.
#[derive(Clone)]
pub struct FakeTool {
    descriptor: ToolDescriptor,
    prepare: Arc<Prepare>,
}

impl FakeTool {
    /// A program tool that prepares its runs with `prepare`.
    pub fn new(
        descriptor: ToolDescriptor,
        prepare: impl Fn(&ValidParams) -> Result<Invocation, ToolError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            descriptor,
            prepare: Arc::new(move |params| prepare(params).map(Run::from)),
        }
    }

    /// An application action that prepares its steps with `prepare`.
    pub fn application(
        descriptor: ToolDescriptor,
        prepare: impl Fn(&ValidParams) -> Result<AppRun, ToolError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            descriptor,
            prepare: Arc::new(move |params| prepare(params).map(Run::from)),
        }
    }
}

impl std::fmt::Debug for FakeTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeTool")
            .field("descriptor", &self.descriptor)
            .finish_non_exhaustive()
    }
}

impl Tool for FakeTool {
    fn descriptor(&self) -> &ToolDescriptor {
        &self.descriptor
    }

    fn prepare(&self, params: &ValidParams) -> Result<Run, ToolError> {
        (self.prepare)(params)
    }
}
