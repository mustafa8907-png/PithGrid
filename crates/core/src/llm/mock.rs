use futures_util::stream;

use crate::llm::{
    ChatRequest, LlmError, LlmEvent, LlmFuture, LlmProvider, LlmStream, Role, Usage,
};

/// Offline provider for UI/tool-loop development without an API key.
#[derive(Debug, Clone)]
pub struct MockProvider {
    model: String,
}

impl Default for MockProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl MockProvider {
    pub fn new() -> Self {
        Self {
            model: "mock".into(),
        }
    }
}

impl LlmProvider for MockProvider {
    fn name(&self) -> &str {
        "mock"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn stream_chat<'a>(&'a self, request: ChatRequest) -> LlmFuture<'a> {
        Box::pin(async move {
            let last = request.messages.last();
            let text = match last {
                Some(message) if message.role == Role::Tool => format!(
                    "mock tool result: {}",
                    truncate(message.content.as_deref().unwrap_or_default(), 240)
                ),
                Some(message) => format!(
                    "mock: {}",
                    truncate(message.content.as_deref().unwrap_or_default(), 500)
                ),
                None => "mock: empty request".into(),
            };
            let input_tokens = request
                .messages
                .iter()
                .map(|message| estimate(message.content.as_deref().unwrap_or_default()))
                .sum();
            let output_tokens = estimate(&text);
            let events = vec![
                LlmEvent::Delta(text),
                LlmEvent::Usage(Usage {
                    input_tokens,
                    output_tokens,
                    ..Usage::default()
                }),
                LlmEvent::Done,
            ];
            let output: LlmStream = Box::pin(stream::iter(
                events.into_iter().map(|event| Ok::<_, LlmError>(event)),
            ));
            Ok(output)
        })
    }
}

fn estimate(text: &str) -> u32 {
    ((text.chars().count() as u32) + 3) / 4
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...");
    out
}
