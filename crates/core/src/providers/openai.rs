use std::{collections::VecDeque, env};

use futures_util::{stream, StreamExt};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::llm::{
    ChatMessage, ChatRequest, LlmError, LlmEvent, LlmFuture, LlmProvider, LlmStream, Role,
    ToolCall, ToolSpec, ThinkingEffort, Usage,
};

use super::common::{http_client, truncate, SseParser};

#[derive(Debug, Clone)]
pub struct OpenAiConfig {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub max_tokens: Option<u32>,
    pub temperature: f32,
    pub include_usage: bool,
    pub thinking_effort: Option<ThinkingEffort>,
    /// Stable cache namespace forwarded to OpenAI-compatible servers that
    /// support `prompt_cache_key` (also useful for local prefix caches).
    pub prompt_cache_key: Option<String>,
}

impl Default for OpenAiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.openai.com/v1".into(),
            api_key: None,
            model: "gpt-4o-mini".into(),
            max_tokens: None,
            temperature: 0.2,
            include_usage: true,
            thinking_effort: None,
            prompt_cache_key: None,
        }
    }
}

impl OpenAiConfig {
    /// Reads OPENAI_BASE_URL, OPENAI_API_KEY, OPENAI_MODEL,
    /// OPENAI_MAX_TOKENS and OPENAI_PROMPT_CACHE_KEY. Works with any
    /// OpenAI-compatible endpoint (Ollama, vLLM, LM Studio, ...) because auth
    /// is optional.
    pub fn from_env() -> Result<Self, LlmError> {
        let mut config = Self::default();
        if let Ok(base) = env::var("OPENAI_BASE_URL") {
            if !base.trim().is_empty() {
                config.base_url = base.trim().trim_end_matches('/').to_string();
            }
        }
        config.api_key = env::var("OPENAI_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty());
        if let Ok(model) = env::var("OPENAI_MODEL") {
            if !model.trim().is_empty() {
                config.model = model.trim().to_string();
            }
        }
        if let Ok(max) = env::var("OPENAI_MAX_TOKENS") {
            config.max_tokens = Some(
                max.trim()
                    .parse()
                    .map_err(|_| LlmError::Config("OPENAI_MAX_TOKENS must be an integer".into()))?,
            );
        }
        if let Ok(value) = env::var("PITHGRID_INCLUDE_USAGE") {
            config.include_usage = matches!(value.trim(), "1" | "true" | "yes");
        }
        config.prompt_cache_key = env::var("OPENAI_PROMPT_CACHE_KEY")
            .ok()
            .or_else(|| env::var("PITHGRID_PROMPT_CACHE_KEY").ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Ok(value) = env::var("PITHGRID_THINKING_EFFORT") {
            config.thinking_effort = ThinkingEffort::from_config(&value)?;
        }
        Ok(config)
    }
}

pub struct OpenAiProvider {
    client: Client,
    endpoint: String,
    config: OpenAiConfig,
}

impl OpenAiProvider {
    pub fn from_env() -> Result<Self, LlmError> {
        Self::new(OpenAiConfig::from_env()?)
    }

    pub fn new(config: OpenAiConfig) -> Result<Self, LlmError> {
        let base = config.base_url.trim_end_matches('/');
        if base.is_empty() {
            return Err(LlmError::Config("base URL is empty".into()));
        }
        if config.api_key.is_none() && base.contains("api.openai.com") {
            return Err(LlmError::Config(
                "OPENAI_API_KEY is not set; use --mock for an offline session".into(),
            ));
        }
        Ok(Self {
            client: http_client()?,
            endpoint: format!("{base}/chat/completions"),
            config,
        })
    }

    fn request_body(&self, request: &ChatRequest) -> Value {
        let mut body = json!({
            "model": self.config.model,
            "messages": request.messages.iter().map(message_json).collect::<Vec<_>>(),
            "stream": true,
            "stream_options": { "include_usage": self.config.include_usage },
            "temperature": self.config.temperature,
        });
        if let Some(effort) = self.config.thinking_effort {
            body["reasoning_effort"] = json!(match effort {
                ThinkingEffort::Low => "low",
                ThinkingEffort::Medium => "medium",
                ThinkingEffort::High => "high",
            });
        }
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(request.tools.iter().map(tool_json).collect());
            body["tool_choice"] = json!("auto");
        }
        if let Some(max_tokens) = self.config.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        if let Some(key) = &self.config.prompt_cache_key {
            body["prompt_cache_key"] = json!(key);
        }
        body
    }
}

impl LlmProvider for OpenAiProvider {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn model(&self) -> &str {
        &self.config.model
    }

    fn stream_chat<'a>(&'a self, request: ChatRequest) -> LlmFuture<'a> {
        Box::pin(async move {
            let body = self.request_body(&request);
            let mut builder = self.client.post(&self.endpoint).json(&body);
            if let Some(key) = &self.config.api_key {
                builder = builder.bearer_auth(key);
            }
            let response = builder
                .send()
                .await
                .map_err(|error| LlmError::Transport(error.to_string()))?;

            let status = response.status();
            if !status.is_success() {
                let detail = response.text().await.unwrap_or_default();
                return Err(LlmError::Api(format!(
                    "HTTP {status}: {}",
                    truncate(&detail, 1_000)
                )));
            }

            let upstream = response.bytes_stream();
            let parser = SseParser::new();
            let pending: VecDeque<LlmEvent> = VecDeque::new();

            let events = stream::try_unfold(
                (upstream, parser, pending, false),
                |(mut upstream, mut parser, mut pending, mut done)| async move {
                    loop {
                        if let Some(event) = pending.pop_front() {
                            return Ok(Some((event, (upstream, parser, pending, done))));
                        }
                        if done {
                            return Ok(None);
                        }
                        match upstream.next().await {
                            Some(Ok(bytes)) => {
                                for payload in parser.push(&bytes) {
                                    if payload.trim() == "[DONE]" {
                                        done = true;
                                        pending.push_back(LlmEvent::Done);
                                    } else {
                                        for event in parse_payload(&payload)? {
                                            pending.push_back(event);
                                        }
                                    }
                                }
                            }
                            Some(Err(error)) => {
                                return Err(LlmError::Transport(error.to_string()));
                            }
                            None => {
                                for payload in parser.finish() {
                                    if payload.trim() != "[DONE]" {
                                        for event in parse_payload(&payload)? {
                                            pending.push_back(event);
                                        }
                                    }
                                }
                                done = true;
                                pending.push_back(LlmEvent::Done);
                            }
                        }
                    }
                },
            );

            let output: LlmStream = Box::pin(events);
            Ok(output)
        })
    }
}

fn message_json(message: &ChatMessage) -> Value {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let mut object = Map::new();
    object.insert("role".into(), json!(role));
    match &message.content {
        Some(content) => {
            object.insert("content".into(), json!(content));
        }
        None if message.tool_calls.is_empty() => {
            object.insert("content".into(), json!(""));
        }
        None => {
            object.insert("content".into(), Value::Null);
        }
    }
    if !message.tool_calls.is_empty() {
        object.insert(
            "tool_calls".into(),
            json!(message
                .tool_calls
                .iter()
                .map(tool_call_json)
                .collect::<Vec<_>>()),
        );
    }
    if let Some(id) = &message.tool_call_id {
        object.insert("tool_call_id".into(), json!(id));
    }
    Value::Object(object)
}

fn tool_call_json(call: &ToolCall) -> Value {
    json!({
        "id": call.id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments }
    })
}

fn tool_json(tool: &ToolSpec) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters
        }
    })
}

#[derive(Debug, Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<UsagePayload>,
    error: Option<ApiError>,
}

#[derive(Debug, Default, Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
}

#[derive(Debug, Default, Deserialize)]
struct Delta {
    content: Option<String>,
    reasoning_content: Option<String>,
    reasoning: Option<String>,
    tool_calls: Option<Vec<ToolDelta>>,
}

#[derive(Debug, Deserialize)]
struct ToolDelta {
    #[serde(default)]
    index: usize,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Debug, Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UsagePayload {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
    prompt_tokens_details: Option<PromptTokensDetails>,
    /// Some OpenAI-compatible servers (for example DeepSeek) report cache
    /// hits as a top-level counter instead of `prompt_tokens_details`.
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: u32,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    message: Option<String>,
}

fn parse_payload(payload: &str) -> Result<Vec<LlmEvent>, LlmError> {
    let chunk: Chunk = serde_json::from_str(payload)
        .map_err(|error| LlmError::Protocol(format!("invalid SSE JSON: {error}")))?;
    if let Some(error) = chunk.error {
        return Err(LlmError::Api(
            error.message.unwrap_or_else(|| "unknown provider error".into()),
        ));
    }

    let mut events = Vec::new();
    for choice in chunk.choices {
        if let Some(thinking) = choice
            .delta
            .reasoning_content
            .or(choice.delta.reasoning)
            .filter(|text| !text.is_empty())
        {
            events.push(LlmEvent::Thinking(thinking));
        }
        if let Some(content) = choice.delta.content {
            if !content.is_empty() {
                events.push(LlmEvent::Delta(content));
            }
        }
        for call in choice.delta.tool_calls.unwrap_or_default() {
            let (name, arguments) = call
                .function
                .map(|function| (function.name, function.arguments))
                .unwrap_or((None, None));
            events.push(LlmEvent::ToolCallDelta {
                index: call.index,
                id: call.id,
                name,
                arguments,
            });
        }
    }
    if let Some(usage) = chunk.usage {
        let cached = usage
            .prompt_tokens_details
            .map(|details| details.cached_tokens)
            .unwrap_or(0)
            .max(usage.prompt_cache_hit_tokens.unwrap_or(0));
        events.push(LlmEvent::Usage(Usage {
            input_tokens: usage.prompt_tokens.saturating_sub(cached),
            output_tokens: usage.completion_tokens,
            cache_read_input_tokens: cached,
            cache_creation_input_tokens: 0,
        }));
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_and_tool_delta() {
        let payload = r#"{"choices":[{"delta":{"content":"hi","tool_calls":[{"index":0,"id":"c1","function":{"name":"exec","arguments":"{"}}]}}]}"#;
        let events = parse_payload(payload).unwrap();
        assert_eq!(events[0], LlmEvent::Delta("hi".into()));
        assert!(matches!(
            &events[1],
            LlmEvent::ToolCallDelta { index: 0, id: Some(id), name: Some(name), .. }
            if id == "c1" && name == "exec"
        ));
    }

    #[test]
    fn parses_reasoning_content_as_thinking() {
        let events = parse_payload(
            r#"{"choices":[{"delta":{"reasoning_content":"plan","content":"answer"}}]}"#,
        )
        .unwrap();
        assert_eq!(
            events,
            vec![
                LlmEvent::Thinking("plan".into()),
                LlmEvent::Delta("answer".into())
            ]
        );
    }

    #[test]
    fn parses_cached_prompt_tokens_without_double_billing() {
        let events = parse_payload(
            r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":80}}}"#,
        )
        .unwrap();
        assert_eq!(
            events[0],
            LlmEvent::Usage(Usage {
                input_tokens: 20,
                output_tokens: 5,
                cache_read_input_tokens: 80,
                cache_creation_input_tokens: 0,
            })
        );
    }

    #[test]
    fn request_body_includes_thinking_effort_when_selected() {
        let provider = OpenAiProvider::new(OpenAiConfig {
            api_key: Some("test".into()),
            thinking_effort: Some(ThinkingEffort::High),
            ..OpenAiConfig::default()
        })
        .unwrap();
        let request = ChatRequest {
            messages: vec![ChatMessage::user("hello")],
            tools: Vec::new(),
        };
        let body = provider.request_body(&request);
        assert_eq!(body["reasoning_effort"], "high");
    }

    #[test]
    fn auto_effort_keeps_provider_default() {
        let provider = OpenAiProvider::new(OpenAiConfig {
            api_key: Some("test".into()),
            ..OpenAiConfig::default()
        })
        .unwrap();
        let request = ChatRequest {
            messages: vec![ChatMessage::user("hello")],
            tools: Vec::new(),
        };
        assert!(provider.request_body(&request).get("reasoning_effort").is_none());
    }

    #[test]
    fn request_body_includes_prompt_cache_key() {
        let provider = OpenAiProvider::new(OpenAiConfig {
            api_key: Some("test".into()),
            prompt_cache_key: Some("workspace-abc".into()),
            ..OpenAiConfig::default()
        })
        .unwrap();
        let body = provider.request_body(&ChatRequest {
            messages: vec![ChatMessage::user("hi")],
            tools: Vec::new(),
        });
        assert_eq!(body["prompt_cache_key"], "workspace-abc");
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn request_body_omits_cache_key_when_unset() {
        let provider = OpenAiProvider::new(OpenAiConfig {
            api_key: Some("test".into()),
            ..OpenAiConfig::default()
        })
        .unwrap();
        let body = provider.request_body(&ChatRequest {
            messages: vec![ChatMessage::user("hi")],
            tools: Vec::new(),
        });
        assert!(body.get("prompt_cache_key").is_none());
    }
}
