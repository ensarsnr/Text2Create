//! Running a request with capability checks, time limits, and cancellation.

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use tokio::time::{Instant, sleep, sleep_until};

use crate::{
    Cancellation, Capability, ChatRequest, ModelDescriptor, OutputFormat, Provider, ProviderError,
    Response, Role, StreamEvent, StructuredOutput,
};

/// The most bytes of output text accepted per requested output token. A
/// token is a few bytes; the limit only stops a stream that runs away.
pub const MAX_OUTPUT_BYTES_PER_TOKEN: usize = 32;

/// The time limits of a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The longest time the whole response may take.
    pub total: Duration,
    /// The longest time without an event, including the wait for the first
    /// one.
    pub idle: Duration,
}

impl Default for Limits {
    /// Ten minutes in total and two minutes without an event. A local model
    /// may need a while to load before it sends anything.
    fn default() -> Self {
        Self {
            total: Duration::from_secs(600),
            idle: Duration::from_secs(120),
        }
    }
}

/// Checks a request against the models of a provider, and returns the
/// requested model.
///
/// Refuses an unknown model, a conversation that does not end with a
/// message from the user, an output limit the model does not allow, and
/// structured output that the model does not support.
pub fn check<'a>(
    models: &'a [ModelDescriptor],
    request: &ChatRequest,
) -> Result<&'a ModelDescriptor, ProviderError> {
    let model = models
        .iter()
        .find(|m| m.id == request.model)
        .ok_or_else(|| ProviderError::UnknownModel {
            model: request.model.clone(),
        })?;
    if request.messages.last().map(|m| m.role) != Some(Role::User) {
        return Err(ProviderError::InvalidRequest {
            reason: "the conversation must end with a message from the user".to_owned(),
        });
    }
    if request.max_output_tokens == 0 || request.max_output_tokens > model.max_output_tokens {
        return Err(ProviderError::InvalidRequest {
            reason: format!(
                "the output limit must be between 1 and {} tokens for `{}`",
                model.max_output_tokens, model.id
            ),
        });
    }
    if let OutputFormat::Json(json) = &request.output {
        let missing = match model.structured_output {
            StructuredOutput::None => Some(Capability::JsonOutput),
            StructuredOutput::JsonObject if json.require_schema => Some(Capability::JsonSchema),
            _ => None,
        };
        if let Some(capability) = missing {
            return Err(ProviderError::Unsupported {
                model: model.id.clone(),
                capability,
            });
        }
        if !json.schema.is_object() {
            return Err(ProviderError::InvalidRequest {
                reason: "the JSON schema must be an object".to_owned(),
            });
        }
    }
    Ok(model)
}

/// Runs a request and returns the complete response.
///
/// The request is checked with [`check`] first; a request that fails the
/// check, or whose cancellation is already cancelled, is not started. Each
/// piece of text is passed to `on_text` as it arrives. The request fails
/// with [`ProviderError::Cancelled`] as soon as `cancel` is cancelled, and
/// with [`ProviderError::TimedOut`] when a limit is reached. When this
/// function returns, the provider's stream has been dropped, which aborts
/// the request.
///
/// The response is not validated beyond its length; see [`Response::json`].
pub async fn run(
    provider: &dyn Provider,
    request: &ChatRequest,
    limits: Limits,
    cancel: &Cancellation,
    mut on_text: impl FnMut(&str),
) -> Result<Response, ProviderError> {
    check(provider.models(), request)?;
    if cancel.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    let max_bytes = (request.max_output_tokens as usize).saturating_mul(MAX_OUTPUT_BYTES_PER_TOKEN);
    let mut events = provider.start(request);
    let mut cancelled = pin!(cancel.cancelled());
    let mut deadline = pin!(sleep_until(Instant::now() + limits.total));
    let mut text = String::new();
    loop {
        let mut idle = pin!(sleep(limits.idle));
        // Cancellation comes first, then the total limit, then the next
        // event, and the idle limit last.
        let next = poll_fn(|cx| {
            if cancelled.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(ProviderError::Cancelled));
            }
            if deadline.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(ProviderError::TimedOut {
                    after: limits.total,
                }));
            }
            if let Poll::Ready(event) = events.as_mut().poll_next(cx) {
                return Poll::Ready(Ok(event));
            }
            if idle.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(ProviderError::TimedOut { after: limits.idle }));
            }
            Poll::Pending
        })
        .await?;
        match next {
            None => {
                return Err(ProviderError::Unavailable {
                    reason: "the response ended before it was complete".to_owned(),
                });
            }
            Some(event) => match event? {
                StreamEvent::TextDelta(delta) => {
                    if text.len() + delta.len() > max_bytes {
                        return Err(ProviderError::InvalidOutput {
                            reason: "it is longer than its token limit allows".to_owned(),
                        });
                    }
                    text.push_str(&delta);
                    on_text(&delta);
                }
                StreamEvent::Finished { reason, usage } => {
                    return Ok(Response {
                        model: request.model.clone(),
                        text,
                        finish: reason,
                        usage,
                    });
                }
            },
        }
    }
}
