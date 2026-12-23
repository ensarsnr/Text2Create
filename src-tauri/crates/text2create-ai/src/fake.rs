//! A scripted provider for deterministic tests (feature `fake`).
//!
//! ```
//! use text2create_ai::fake::{FakeProvider, Step};
//! use text2create_ai::{FinishReason, StreamEvent};
//!
//! let provider = FakeProvider::new(vec![FakeProvider::model("fake-json")]);
//! provider.push([
//!     Step::Event(StreamEvent::TextDelta("{\"ok\":".to_owned())),
//!     Step::Event(StreamEvent::TextDelta("true}".to_owned())),
//!     Step::Event(StreamEvent::Finished { reason: FinishReason::Completed, usage: None }),
//! ]);
//! ```

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::time::Sleep;

use crate::{
    ChatRequest, EventStream, FinishReason, ModelDescriptor, Provider, ProviderError, StreamEvent,
    StructuredOutput, Usage,
};

/// One step of a scripted response.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Yields an event.
    Event(StreamEvent),
    /// Yields an error.
    Fail(ProviderError),
    /// Waits, on the Tokio clock, before the next step.
    Wait(Duration),
    /// Never yields anything again, like a provider that stopped responding.
    Hang,
}

/// A provider that answers each request with the next scripted response and
/// records the requests it receives.
#[derive(Debug)]
pub struct FakeProvider {
    models: Vec<ModelDescriptor>,
    scripts: Mutex<VecDeque<Vec<Step>>>,
    requests: Mutex<Vec<ChatRequest>>,
    open: Arc<AtomicUsize>,
}

impl FakeProvider {
    /// A provider with these models and no scripted responses.
    pub fn new(models: Vec<ModelDescriptor>) -> Self {
        Self {
            models,
            scripts: Mutex::default(),
            requests: Mutex::default(),
            open: Arc::default(),
        }
    }

    /// A streaming model with schema-constrained output and generous limits.
    pub fn model(id: &str) -> ModelDescriptor {
        ModelDescriptor {
            id: id.to_owned(),
            context_tokens: 128_000,
            max_output_tokens: 8_000,
            structured_output: StructuredOutput::JsonSchema,
            tool_calling: false,
            streaming: true,
        }
    }

    /// Adds the response to the next request that has none yet.
    pub fn push(&self, steps: impl IntoIterator<Item = Step>) {
        self.scripts
            .lock()
            .unwrap()
            .push_back(steps.into_iter().collect());
    }

    /// Adds a response that streams `pieces` and completes.
    pub fn push_text<'a>(&self, pieces: impl IntoIterator<Item = &'a str>) {
        let mut steps: Vec<Step> = pieces
            .into_iter()
            .map(|p| Step::Event(StreamEvent::TextDelta(p.to_owned())))
            .collect();
        steps.push(Step::Event(StreamEvent::Finished {
            reason: FinishReason::Completed,
            usage: Some(Usage {
                input_tokens: 10,
                output_tokens: steps.len() as u32,
            }),
        }));
        self.push(steps);
    }

    /// The requests started so far, oldest first.
    pub fn requests(&self) -> Vec<ChatRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// The number of responses that have not been dropped yet. A caller that
    /// is done with a response must have dropped it, which aborts a real
    /// request.
    pub fn open_responses(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }
}

impl Provider for FakeProvider {
    fn name(&self) -> &str {
        "Fake"
    }

    fn models(&self) -> &[ModelDescriptor] {
        &self.models
    }

    fn start(&self, request: &ChatRequest) -> EventStream {
        self.requests.lock().unwrap().push(request.clone());
        let steps = self.scripts.lock().unwrap().pop_front().unwrap_or_else(|| {
            vec![Step::Fail(ProviderError::Unavailable {
                reason: "the fake provider has no scripted response".to_owned(),
            })]
        });
        self.open.fetch_add(1, Ordering::SeqCst);
        Box::pin(FakeStream {
            steps: steps.into(),
            wait: None,
            open: Arc::clone(&self.open),
        })
    }
}

/// Lets a test keep the provider while the code under test owns it, as the
/// adapters that [`crate::service::Registry`] creates.
impl Provider for Arc<FakeProvider> {
    fn name(&self) -> &str {
        FakeProvider::name(self)
    }

    fn models(&self) -> &[ModelDescriptor] {
        FakeProvider::models(self)
    }

    fn start(&self, request: &ChatRequest) -> EventStream {
        FakeProvider::start(self, request)
    }
}

struct FakeStream {
    steps: VecDeque<Step>,
    wait: Option<Pin<Box<Sleep>>>,
    open: Arc<AtomicUsize>,
}

impl futures_core::Stream for FakeStream {
    type Item = Result<StreamEvent, ProviderError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if let Some(wait) = self.wait.as_mut() {
                if wait.as_mut().poll(cx).is_pending() {
                    return Poll::Pending;
                }
                self.wait = None;
            }
            match self.steps.pop_front() {
                None => return Poll::Ready(None),
                Some(Step::Event(event)) => return Poll::Ready(Some(Ok(event))),
                Some(Step::Fail(error)) => return Poll::Ready(Some(Err(error))),
                Some(Step::Wait(duration)) => {
                    self.wait = Some(Box::pin(tokio::time::sleep(duration)))
                }
                Some(Step::Hang) => {
                    self.steps.push_front(Step::Hang);
                    return Poll::Pending;
                }
            }
        }
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}
