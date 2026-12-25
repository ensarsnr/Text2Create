//! A configurable fake tool, for tests of the registry and its callers. It
//! never runs anything either.

use std::sync::Arc;

use crate::descriptor::ToolDescriptor;
use crate::invocation::Invocation;
use crate::params::ValidParams;
use crate::registry::{Tool, ToolError};

type Prepare = dyn Fn(&ValidParams) -> Result<Invocation, ToolError> + Send + Sync;

/// A tool with a given declaration whose runs come from a function.
#[derive(Clone)]
pub struct FakeTool {
    descriptor: ToolDescriptor,
    prepare: Arc<Prepare>,
}

impl FakeTool {
    /// A tool that prepares its runs with `prepare`.
    pub fn new(
        descriptor: ToolDescriptor,
        prepare: impl Fn(&ValidParams) -> Result<Invocation, ToolError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            descriptor,
            prepare: Arc::new(prepare),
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

    fn prepare(&self, params: &ValidParams) -> Result<Invocation, ToolError> {
        (self.prepare)(params)
    }
}
