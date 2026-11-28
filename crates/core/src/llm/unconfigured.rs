use crate::llm::{ChatRequest, LlmError, LlmFuture, LlmProvider, LlmStream};

/// Placeholder used before a real provider is connected. Every chat request
/// fails with guidance instead of pretending to answer offline, so an
/// API-key-less start cannot look like a working agent.
#[derive(Debug, Clone, Default)]
pub struct UnconfiguredProvider;

impl UnconfiguredProvider {
    pub fn new() -> Self {
        Self
    }
}

impl LlmProvider for UnconfiguredProvider {
    fn name(&self) -> &str {
        "not connected"
    }

    fn model(&self) -> &str {
        "-"
    }

    fn stream_chat<'a>(&'a self, _request: ChatRequest) -> LlmFuture<'a> {
        Box::pin(async move {
            Err::<LlmStream, _>(LlmError::Config(
                "No provider is connected. Run /model to connect Claude, ChatGPT, Gemini or an OpenAI-compatible endpoint."
                    .into(),
            ))
        })
    }
}
