use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};
use pithgrid_core::{AgentEvent, ChatMessage, CostUpdate, Role, ThinkingEffort};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use serde_json::Value;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    input::InputEditor,
    providers::{Connection, ProviderKind},
};

const BORDER: Color = Color::DarkGray;
const USER: Color = Color::Cyan;
const ASSISTANT: Color = Color::Green;
const TOOL: Color = Color::Blue;
const THINKING: Color = Color::Magenta;
const WARNING: Color = Color::Yellow;
const ERROR: Color = Color::Red;

pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/new", "Yeni oturum başlat"),
    ("/sessions", "Kayıtlı oturumları aç"),
    ("/compact", "Bağlamı sıkıştır"),
    ("/help", "Yardımı göster"),
    ("/thinking", "Thinking effort seç"),
    ("/quit", "Uygulamadan çık"),
    ("/q", "Uygulamadan çık"),
    ("/models", "Sağlayıcı ve model seç"),
];

#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
}

#[derive(Debug, Clone)]
struct ToolOutput {
    text: String,
    is_error: bool,
}

#[derive(Debug, Clone)]
struct ToolBlock {
    id: String,
    name: String,
    arguments: Value,
    output: Option<ToolOutput>,
    expanded: bool,
}

#[derive(Debug, Clone)]
enum ChatEntry {
    User(String),
    Assistant { text: String, streaming: bool },
    Thinking {
        id: String,
        text: String,
        streaming: bool,
        expanded: bool,
    },
    Tool(ToolBlock),
    Pruned { removed: usize, summary: String },
    Notice(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct ClickTarget {
    pub rect: Rect,
    pub block_id: String,
}

#[derive(Debug, Clone)]
pub struct BlockRange {
    pub id: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug)]
pub struct RenderedChat {
    pub lines: Vec<Line<'static>>,
    pub blocks: Vec<BlockRange>,
}

#[derive(Debug)]
pub enum Overlay {
    Models(ModelModal),
    Sessions(SessionsModal),
    Thinking(ThinkingModal),
}

#[derive(Debug)]
pub struct ThinkingModal {
    pub selected: usize,
}

#[derive(Debug)]
pub enum ModelModal {
    Providers { selected: usize },
    BaseUrl {
        kind: ProviderKind,
        input: InputEditor,
    },
    ApiKey {
        kind: ProviderKind,
        base_url: String,
        input: InputEditor,
        error: Option<String>,
    },
    Loading {
        connection: Connection,
    },
    Models {
        connection: Connection,
        models: Vec<String>,
        selected: usize,
        manual: bool,
        manual_input: InputEditor,
        error: Option<String>,
    },
}

#[derive(Debug)]
pub struct SessionsModal {
    pub ids: Vec<String>,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Submit(String),
    Quit,
    Cancel,
    Approve { id: String, allowed: bool },
    Scroll(i32),
    FetchModels(Connection),
    ConnectProvider(Connection),
    ResumeSession(String),
    SetThinking(Option<ThinkingEffort>),
}

pub struct App {
    pub provider: String,
    pub model: String,
    pub repo_map_tokens: usize,
    pub session_id: Option<String>,
    pub thinking_effort: Option<ThinkingEffort>,
    pub cost: Option<CostUpdate>,
    entries: Vec<ChatEntry>,
    pub pending_approval: Option<ApprovalRequest>,
    pub overlay: Option<Overlay>,
    pub auto_approve_session: bool,
    pub busy: bool,
    pub follow_tail: bool,
    pub chat_scroll: u16,
    pub chat_viewport: u16,
    pub chat_width: u16,
    pub input: InputEditor,
    pub click_targets: Vec<ClickTarget>,
    pub animation_frame: u64,
    pub stop_armed: bool,
    stop_deadline: Option<Instant>,
    slash_selected: usize,
    slash_dismissed: bool,
    focused_block: Option<String>,
}

impl App {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        repo_map_tokens: usize,
        session_id: Option<String>,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            repo_map_tokens,
            session_id,
            thinking_effort: None,
            cost: None,
            entries: Vec::new(),
            pending_approval: None,
            overlay: None,
            auto_approve_session: false,
            busy: false,
            follow_tail: true,
            chat_scroll: 0,
            chat_viewport: 1,
            chat_width: 40,
            input: InputEditor::default(),
            click_targets: Vec::new(),
            animation_frame: 0,
            stop_armed: false,
            stop_deadline: None,
            slash_selected: 0,
            slash_dismissed: false,
            focused_block: None,
        }
    }

    pub fn restore_history(&mut self, messages: &[ChatMessage]) {
        for message in messages {
            match message.role {
                Role::System => {}
                Role::User => {
                    if let Some(text) = &message.content {
                        self.entries.push(ChatEntry::User(text.clone()));
                    }
                }
                Role::Assistant => {
                    if let Some(text) = &message.content {
                        if !text.is_empty() {
                            self.entries.push(ChatEntry::Assistant {
                                text: text.clone(),
                                streaming: false,
                            });
                        }
                    }
                    for call in &message.tool_calls {
                        let arguments =
                            serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                        self.entries.push(ChatEntry::Tool(ToolBlock {
                            id: call.id.clone(),
                            name: call.name.clone(),
                            arguments,
                            output: None,
                            expanded: false,
                        }));
                    }
                }
                Role::Tool => {
                    let output = message.content.clone().unwrap_or_default();
                    let matched = message
                        .tool_call_id
                        .as_deref()
                        .is_some_and(|id| self.set_tool_output(id, output.clone(), false));
                    if !matched {
                        self.entries.push(ChatEntry::Tool(ToolBlock {
                            id: message.tool_call_id.clone().unwrap_or_default(),
                            name: "tool".into(),
                            arguments: Value::Null,
                            output: Some(ToolOutput {
                                text: output,
                                is_error: false,
                            }),
                            expanded: false,
                        }));
                    }
                }
            }
        }
    }

    pub fn reset_chat(&mut self) {
        self.entries.clear();
        self.cost = None;
        self.pending_approval = None;
        self.busy = false;
        self.follow_tail = true;
        self.chat_scroll = 0;
        self.focused_block = None;
        self.stop_armed = false;
        self.stop_deadline = None;
        self.input.clear();
    }

    pub fn set_provider(&mut self, provider: String, model: String, session_id: Option<String>) {
        self.provider = provider;
        self.model = model;
        self.session_id = session_id;
    }

    pub fn set_thinking_effort(&mut self, effort: Option<ThinkingEffort>) {
        self.thinking_effort = effort;
    }

    pub fn push_user(&mut self, text: String) {
        self.entries.push(ChatEntry::User(text));
        self.busy = true;
        self.follow_tail = true;
        self.chat_scroll = 0;
    }

    pub fn push_notice(&mut self, text: impl Into<String>) {
        self.entries.push(ChatEntry::Notice(text.into()));
        self.follow_tail = true;
    }

    pub fn handle_event(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::TokenStream(text) => {
                self.seal_thinking();
                if let Some(ChatEntry::Assistant {
                    text: existing,
                    streaming: true,
                }) = self.entries.last_mut()
                {
                    existing.push_str(&text);
                } else {
                    self.entries.push(ChatEntry::Assistant {
                        text,
                        streaming: true,
                    });
                }
            }
            AgentEvent::Thinking(text) => {
                if let Some(ChatEntry::Thinking {
                    text: existing,
                    streaming: true,
                    ..
                }) = self.entries.last_mut()
                {
                    existing.push_str(&text);
                } else {
                    let id = format!("thinking-{}", self.entries.len());
                    self.entries.push(ChatEntry::Thinking {
                        id,
                        text,
                        streaming: true,
                        expanded: false,
                    });
                }
            }
            AgentEvent::ToolCall {
                id,
                name,
                arguments,
            } => {
                self.seal_streams();
                self.entries.push(ChatEntry::Tool(ToolBlock {
                    id,
                    name,
                    arguments,
                    output: None,
                    expanded: false,
                }));
            }
            AgentEvent::ToolResult {
                id,
                name,
                output,
                is_error,
            } => {
                self.seal_streams();
                if !self.set_tool_output(&id, output.clone(), is_error) {
                    self.entries.push(ChatEntry::Tool(ToolBlock {
                        id,
                        name,
                        arguments: Value::Null,
                        output: Some(ToolOutput {
                            text: output,
                            is_error,
                        }),
                        expanded: false,
                    }));
                }
            }
            AgentEvent::CostUpdate(cost) => self.cost = Some(cost),
            AgentEvent::ApprovalRequired {
                id,
                tool,
                arguments,
            } => {
                self.seal_streams();
                self.busy = true;
                self.pending_approval = Some(ApprovalRequest { id, tool, arguments });
            }
            AgentEvent::Compacted { summary, removed } => {
                self.seal_streams();
                self.entries.push(ChatEntry::Pruned { removed, summary });
            }
            AgentEvent::Error(message) => {
                self.seal_streams();
                self.entries.push(ChatEntry::Error(message));
            }
            AgentEvent::TurnDone => {
                self.seal_streams();
                self.busy = false;
                self.stop_armed = false;
                self.stop_deadline = None;
            }
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Action {
        if let Some(overlay) = self.overlay.take() {
            let (next, action) = self.handle_overlay(overlay, code, modifiers);
            self.overlay = next;
            return action;
        }

        if let Some(request) = self.pending_approval.take() {
            if let KeyCode::Char(character) = code {
                let allowed = match character.to_ascii_lowercase() {
                    'y' | 'e' => Some(true),
                    'n' | 'h' => Some(false),
                    'a' => {
                        self.auto_approve_session = true;
                        Some(true)
                    }
                    _ => None,
                };
                if let Some(allowed) = allowed {
                    return Action::Approve {
                        id: request.id,
                        allowed,
                    };
                }
            }
            self.pending_approval = Some(request);
            return Action::None;
        }

        if self.slash_menu_visible() {
            match code {
                KeyCode::Up => {
                    self.slash_selected = self.slash_selected.saturating_sub(1);
                    return Action::None;
                }
                KeyCode::Down => {
                    let count = self.slash_matches().len();
                    if count > 0 {
                        self.slash_selected = (self.slash_selected + 1).min(count - 1);
                    }
                    return Action::None;
                }
                KeyCode::Tab | KeyCode::Enter => {
                    if let Some(command) = self.slash_matches().get(self.slash_selected) {
                        let command = (*command).to_string();
                        self.input.take();
                        self.slash_dismissed = false;
                        return Action::Submit(command);
                    }
                }
                KeyCode::Esc => {
                    self.slash_dismissed = true;
                    return Action::None;
                }
                _ => {}
            }
        }

        if code == KeyCode::Esc && self.busy {
            if self.stop_armed
                && self.stop_deadline.is_some_and(|deadline| Instant::now() < deadline)
            {
                self.stop_armed = false;
                self.stop_deadline = None;
                return Action::Cancel;
            }
            self.stop_armed = true;
            self.stop_deadline = Some(Instant::now() + Duration::from_millis(1_800));
            return Action::None;
        }
        self.stop_armed = false;
        self.stop_deadline = None;

        if modifiers.contains(KeyModifiers::CONTROL) {
            return match code {
                KeyCode::Char('c' | 'd') => Action::Quit,
                KeyCode::Char('u') => {
                    self.input.clear();
                    Action::None
                }
                KeyCode::Char('e') => {
                    self.toggle_focused_block();
                    Action::None
                }
                KeyCode::Char('t') => {
                    self.toggle_last_block();
                    Action::None
                }
                KeyCode::Char('b') => {
                    self.cycle_block(1);
                    Action::None
                }
                _ => Action::None,
            };
        }

        match code {
            KeyCode::Enter if modifiers.contains(KeyModifiers::SHIFT) => {
                self.input.newline();
                self.slash_dismissed = false;
                Action::None
            }
            KeyCode::Enter => {
                self.slash_dismissed = false;
                Action::Submit(self.input.take())
            }
            KeyCode::Char('t') => {
                self.toggle_last_block();
                Action::None
            }
            KeyCode::Char('[') => {
                self.cycle_block(-1);
                Action::None
            }
            KeyCode::Char(']') => {
                self.cycle_block(1);
                Action::None
            }
            KeyCode::Char(character) => {
                self.input.insert(character);
                self.slash_dismissed = false;
                self.slash_selected = 0;
                Action::None
            }
            KeyCode::Backspace => {
                self.input.backspace();
                self.slash_dismissed = false;
                self.slash_selected = 0;
                Action::None
            }
            KeyCode::Delete => {
                self.input.delete();
                Action::None
            }
            KeyCode::Left => {
                self.input.move_left();
                Action::None
            }
            KeyCode::Right => {
                self.input.move_right();
                Action::None
            }
            KeyCode::Up => {
                self.input.move_up();
                Action::None
            }
            KeyCode::Down => {
                self.input.move_down();
                Action::None
            }
            KeyCode::Home => {
                self.input.home();
                Action::None
            }
            KeyCode::End => {
                self.input.end();
                Action::None
            }
            KeyCode::PageUp => Action::Scroll(-10),
            KeyCode::PageDown => Action::Scroll(10),
            KeyCode::Tab => {
                self.cycle_block(1);
                Action::None
            }
            KeyCode::Esc => {
                self.input.clear();
                Action::None
            }
            _ => Action::None,
        }
    }

    pub fn tick(&mut self) {
        self.animation_frame = self.animation_frame.wrapping_add(1);
        if self
            .stop_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.stop_armed = false;
            self.stop_deadline = None;
        }
    }

    pub fn spinner(&self) -> &'static str {
        match self.animation_frame % 4 {
            0 => "|",
            1 => "/",
            2 => "-",
            _ => "\\",
        }
    }

    pub fn stop_warning(&self) -> bool {
        self.stop_armed
    }

    pub fn slash_menu_visible(&self) -> bool {
        !self.slash_dismissed
            && self.overlay.is_none()
            && self.input.text().starts_with('/')
            && !self.input.text().contains(char::is_whitespace)
    }

    pub fn slash_matches(&self) -> Vec<&'static str> {
        let input = self.input.text();
        SLASH_COMMANDS
            .iter()
            .map(|(command, _)| *command)
            .filter(|command| command.starts_with(&input))
            .collect()
    }

    pub fn slash_selected(&self) -> usize {
        self.slash_selected.min(self.slash_matches().len().saturating_sub(1))
    }

    pub fn open_models(&mut self) {
        self.overlay = Some(Overlay::Models(ModelModal::Providers { selected: 0 }));
    }

    pub fn open_thinking(&mut self) {
        let selected = match self.thinking_effort {
            None => 0,
            Some(ThinkingEffort::Low) => 1,
            Some(ThinkingEffort::Medium) => 2,
            Some(ThinkingEffort::High) => 3,
        };
        self.overlay = Some(Overlay::Thinking(ThinkingModal { selected }));
    }

    pub fn open_sessions(&mut self, ids: Vec<String>) {
        self.overlay = Some(Overlay::Sessions(SessionsModal { ids, selected: 0 }));
    }

    pub fn finish_model_fetch(&mut self, result: Result<Vec<String>, String>) {
        let Some(Overlay::Models(ModelModal::Loading { connection })) = self.overlay.take() else {
            return;
        };
        match result {
            Ok(models) => {
                self.overlay = Some(Overlay::Models(ModelModal::Models {
                    connection,
                    models,
                    selected: 0,
                    manual: false,
                    manual_input: InputEditor::default(),
                    error: None,
                }));
            }
            Err(error) => {
                self.overlay = Some(Overlay::Models(ModelModal::Models {
                    connection,
                    models: Vec::new(),
                    selected: 0,
                    manual: false,
                    manual_input: InputEditor::default(),
                    error: Some(error),
                }));
            }
        }
    }

    pub fn handle_mouse_click(&mut self, x: u16, y: u16) {
        if let Some(target) = self
            .click_targets
            .iter()
            .find(|target| target.rect.contains((x, y).into()))
        {
            let id = target.block_id.clone();
            self.focused_block = Some(id.clone());
            self.toggle_block(&id);
        }
    }

    pub fn scroll_chat(&mut self, delta: i32) {
        let total = self.render_chat(self.chat_width).lines.len() as u32;
        let viewport = self.chat_viewport.max(1) as u32;
        let maximum = total.saturating_sub(viewport);
        let current = if self.follow_tail {
            maximum
        } else {
            self.chat_scroll as u32
        };
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta as u32).min(maximum)
        };
        if next == maximum {
            self.follow_tail = true;
            self.chat_scroll = 0;
        } else {
            self.follow_tail = false;
            self.chat_scroll = next as u16;
        }
    }

    pub fn current_scroll(&self, total_lines: usize) -> u16 {
        let maximum = total_lines.saturating_sub(self.chat_viewport as usize);
        if self.follow_tail {
            maximum as u16
        } else {
            self.chat_scroll.min(maximum as u16)
        }
    }

    pub fn status(&self) -> &'static str {
        if self.pending_approval.is_some() {
            "approval"
        } else if self.busy {
            "working"
        } else if self.auto_approve_session {
            "auto"
        } else {
            "ready"
        }
    }

    #[cfg(test)]
    pub fn chat_lines(&self, width: u16) -> Vec<Line<'static>> {
        self.render_chat(width).lines
    }

    pub fn render_chat(&self, width: u16) -> RenderedChat {
        let width = width.max(20) as usize;
        let mut lines = Vec::new();
        let mut blocks = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if index > 0 {
                lines.push(Line::from(""));
            }
            match entry {
                ChatEntry::User(text) => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "you",
                            Style::default().fg(USER).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(":", Style::default().fg(BORDER)),
                    ]));
                    push_prefixed(&mut lines, text, width, "┃ ", Style::default().fg(USER));
                }
                ChatEntry::Assistant { text, streaming } => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "pithgrid",
                            Style::default()
                                .fg(ASSISTANT)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            if *streaming { " ..." } else { ":" },
                            Style::default().fg(BORDER),
                        ),
                    ]));
                    push_prefixed(
                        &mut lines,
                        text,
                        width,
                        "┃ ",
                        Style::default().fg(ASSISTANT),
                    );
                }
                ChatEntry::Thinking {
                    id,
                    text,
                    streaming,
                    expanded,
                } => {
                    let start = lines.len();
                    let focused = self.focused_block.as_deref() == Some(id.as_str());
                    let color = if focused { Color::LightMagenta } else { THINKING };
                    let title = if *streaming {
                        format!("[thinking] {}", self.spinner())
                    } else {
                        "[thinking]".to_string()
                    };
                    lines.push(border_line(width, &title, '┌', '┐', color));
                    if *expanded {
                        for line in hard_wrap(text, width.saturating_sub(4).max(1)) {
                            push_box_line(&mut lines, &line, width, Style::default().fg(color));
                        }
                    } else {
                        let preview = text.lines().next().unwrap_or("");
                        push_box_line(
                            &mut lines,
                            &format!("{preview}  [click/Ctrl+t to expand]"),
                            width,
                            Style::default().fg(color),
                        );
                    }
                    lines.push(border_line(width, "", '└', '┘', color));
                    blocks.push(BlockRange {
                        id: id.clone(),
                        start,
                        end: lines.len(),
                    });
                }
                ChatEntry::Tool(tool) => {
                    let start = lines.len();
                    render_tool(&mut lines, tool, width, self.focused_block.as_deref());
                    blocks.push(BlockRange {
                        id: tool.id.clone(),
                        start,
                        end: lines.len(),
                    });
                }
                ChatEntry::Pruned { removed, summary } => {
                    lines.push(border_line(width, "[Pruned]", '┌', '┐', WARNING));
                    let detail = format!("context compacted; {removed} messages replaced");
                    push_box_line(
                        &mut lines,
                        &detail,
                        width,
                        Style::default().fg(WARNING),
                    );
                    for line in hard_wrap(summary, width.saturating_sub(4).max(1)) {
                        push_box_line(
                            &mut lines,
                            &line,
                            width,
                            Style::default().fg(WARNING),
                        );
                    }
                    lines.push(border_line(width, "", '└', '┘', WARNING));
                }
                ChatEntry::Notice(text) => {
                    push_prefixed(&mut lines, text, width, "· ", Style::default().fg(BORDER));
                }
                ChatEntry::Error(text) => {
                    push_prefixed(&mut lines, text, width, "! ", Style::default().fg(ERROR));
                }
            }
        }
        RenderedChat { lines, blocks }
    }

    fn handle_overlay(
        &mut self,
        overlay: Overlay,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> (Option<Overlay>, Action) {
        match overlay {
            Overlay::Sessions(mut modal) => {
                match code {
                    KeyCode::Up => modal.selected = modal.selected.saturating_sub(1),
                    KeyCode::Down => {
                        modal.selected = (modal.selected + 1).min(modal.ids.len().saturating_sub(1));
                    }
                    KeyCode::Enter => {
                        if let Some(id) = modal.ids.get(modal.selected).cloned() {
                            return (None, Action::ResumeSession(id));
                        }
                    }
                    KeyCode::Esc => return (None, Action::None),
                    _ => {}
                }
                (Some(Overlay::Sessions(modal)), Action::None)
            }
            Overlay::Thinking(mut modal) => {
                match code {
                    KeyCode::Up => modal.selected = modal.selected.saturating_sub(1),
                    KeyCode::Down => modal.selected = (modal.selected + 1).min(3),
                    KeyCode::Enter => {
                        let effort = match modal.selected {
                            1 => Some(ThinkingEffort::Low),
                            2 => Some(ThinkingEffort::Medium),
                            3 => Some(ThinkingEffort::High),
                            _ => None,
                        };
                        return (None, Action::SetThinking(effort));
                    }
                    KeyCode::Esc => return (None, Action::None),
                    _ => {}
                }
                (Some(Overlay::Thinking(modal)), Action::None)
            }
            Overlay::Models(modal) => self.handle_model_modal(modal, code, modifiers),
        }
    }

    fn handle_model_modal(
        &mut self,
        modal: ModelModal,
        code: KeyCode,
        _modifiers: KeyModifiers,
    ) -> (Option<Overlay>, Action) {
        match modal {
            ModelModal::Providers { mut selected } => {
                match code {
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => {
                        selected = (selected + 1).min(ProviderKind::ALL.len() - 1);
                    }
                    KeyCode::Enter => {
                        let kind = ProviderKind::ALL[selected];
                        if kind.needs_base_url() {
                            return (
                                Some(Overlay::Models(ModelModal::BaseUrl {
                                    kind,
                                    input: InputEditor::from_text(kind.default_base_url()),
                                })),
                                Action::None,
                            );
                        }
                        return (
                            Some(Overlay::Models(ModelModal::ApiKey {
                                kind,
                                base_url: kind.default_base_url().to_string(),
                                input: InputEditor::default(),
                                error: None,
                            })),
                            Action::None,
                        );
                    }
                    KeyCode::Esc => return (None, Action::None),
                    _ => {}
                }
                (
                    Some(Overlay::Models(ModelModal::Providers { selected })),
                    Action::None,
                )
            }
            ModelModal::BaseUrl { kind, mut input } => match code {
                KeyCode::Char(character) => {
                    input.insert(character);
                    (Some(Overlay::Models(ModelModal::BaseUrl { kind, input })), Action::None)
                }
                KeyCode::Backspace => {
                    input.backspace();
                    (Some(Overlay::Models(ModelModal::BaseUrl { kind, input })), Action::None)
                }
                KeyCode::Enter => {
                    let base_url = input.text().trim().to_string();
                    if base_url.is_empty() {
                        return (Some(Overlay::Models(ModelModal::BaseUrl { kind, input })), Action::None);
                    }
                    (
                        Some(Overlay::Models(ModelModal::ApiKey {
                            kind,
                            base_url,
                            input: InputEditor::default(),
                            error: None,
                        })),
                        Action::None,
                    )
                }
                KeyCode::Esc => (
                    Some(Overlay::Models(ModelModal::Providers { selected: 0 })),
                    Action::None,
                ),
                _ => (Some(Overlay::Models(ModelModal::BaseUrl { kind, input })), Action::None),
            },
            ModelModal::ApiKey {
                kind,
                base_url,
                mut input,
                error: _,
            } => match code {
                KeyCode::Char(character) => {
                    input.insert(character);
                    (
                        Some(Overlay::Models(ModelModal::ApiKey {
                            kind,
                            base_url,
                            input,
                            error: None,
                        })),
                        Action::None,
                    )
                }
                KeyCode::Backspace => {
                    input.backspace();
                    (
                        Some(Overlay::Models(ModelModal::ApiKey {
                            kind,
                            base_url,
                            input,
                            error: None,
                        })),
                        Action::None,
                    )
                }
                KeyCode::Enter => {
                    let api_key = input.text().trim().to_string();
                    if api_key.is_empty() && kind != ProviderKind::OpenAiCompat {
                        return (
                            Some(Overlay::Models(ModelModal::ApiKey {
                                kind,
                                base_url,
                                input,
                                error: Some("API key gerekli".into()),
                            })),
                            Action::None,
                        );
                    }
                    let connection = Connection {
                        kind,
                        api_key,
                        base_url,
                        model: kind.default_model().to_string(),
                        thinking_effort: None,
                    };
                    (
                        Some(Overlay::Models(ModelModal::Loading {
                            connection: connection.clone(),
                        })),
                        Action::FetchModels(connection),
                    )
                }
                KeyCode::Esc => (
                    Some(Overlay::Models(ModelModal::Providers { selected: 0 })),
                    Action::None,
                ),
                _ => (
                    Some(Overlay::Models(ModelModal::ApiKey {
                        kind,
                        base_url,
                        input,
                        error: None,
                    })),
                    Action::None,
                ),
            },
            ModelModal::Loading { connection } => {
                (Some(Overlay::Models(ModelModal::Loading { connection })), Action::None)
            }
            ModelModal::Models {
                connection,
                models,
                mut selected,
                manual,
                mut manual_input,
                error,
            } => {
                if manual {
                    return match code {
                        KeyCode::Char(character) => {
                            manual_input.insert(character);
                            (
                                Some(Overlay::Models(ModelModal::Models {
                                    connection,
                                    models,
                                    selected,
                                    manual: true,
                                    manual_input,
                                    error: None,
                                })),
                                Action::None,
                            )
                        }
                        KeyCode::Backspace => {
                            manual_input.backspace();
                            (
                                Some(Overlay::Models(ModelModal::Models {
                                    connection,
                                    models,
                                    selected,
                                    manual: true,
                                    manual_input,
                                    error: None,
                                })),
                                Action::None,
                            )
                        }
                        KeyCode::Enter => {
                            let model = manual_input.text().trim().to_string();
                            if model.is_empty() {
                                return (
                                    Some(Overlay::Models(ModelModal::Models {
                                        connection,
                                        models,
                                        selected,
                                        manual: true,
                                        manual_input,
                                        error: Some("model adı gerekli".into()),
                                    })),
                                    Action::None,
                                );
                            }
                            let mut connection = connection;
                            connection.model = model;
                            (None, Action::ConnectProvider(connection))
                        }
                        KeyCode::Esc => (
                            Some(Overlay::Models(ModelModal::Models {
                                connection,
                                models,
                                selected,
                                manual: false,
                                manual_input: InputEditor::default(),
                                error: None,
                            })),
                            Action::None,
                        ),
                        _ => (
                            Some(Overlay::Models(ModelModal::Models {
                                connection,
                                models,
                                selected,
                                manual: true,
                                manual_input,
                                error: None,
                            })),
                            Action::None,
                        ),
                    };
                }
                match code {
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => {
                        selected = (selected + 1).min(models.len().saturating_sub(1));
                    }
                    KeyCode::Char('m' | 'M') => {
                        return (
                            Some(Overlay::Models(ModelModal::Models {
                                connection,
                                models,
                                selected,
                                manual: true,
                                manual_input: InputEditor::default(),
                                error: None,
                            })),
                            Action::None,
                        );
                    }
                    KeyCode::Enter => {
                        if let Some(model) = models.get(selected).cloned() {
                            let mut connection = connection;
                            connection.model = model;
                            return (None, Action::ConnectProvider(connection));
                        }
                    }
                    KeyCode::Esc => return (None, Action::None),
                    _ => {}
                }
                (
                    Some(Overlay::Models(ModelModal::Models {
                        connection,
                        models,
                        selected,
                        manual: false,
                        manual_input,
                        error,
                    })),
                    Action::None,
                )
            }
        }
    }

    fn seal_streams(&mut self) {
        for entry in &mut self.entries {
            match entry {
                ChatEntry::Assistant { streaming, .. } | ChatEntry::Thinking { streaming, .. } => {
                    *streaming = false;
                }
                _ => {}
            }
        }
    }

    fn seal_thinking(&mut self) {
        if let Some(ChatEntry::Thinking { streaming, .. }) = self.entries.last_mut() {
            *streaming = false;
        }
    }

    fn set_tool_output(&mut self, id: &str, output: String, is_error: bool) -> bool {
        for entry in self.entries.iter_mut().rev() {
            if let ChatEntry::Tool(tool) = entry {
                if tool.id == id {
                    tool.output = Some(ToolOutput {
                        text: output,
                        is_error,
                    });
                    return true;
                }
            }
        }
        false
    }

    fn block_ids(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                ChatEntry::Thinking { id, .. } => Some(id.clone()),
                ChatEntry::Tool(tool) => Some(tool.id.clone()),
                _ => None,
            })
            .collect()
    }

    fn toggle_block(&mut self, id: &str) {
        for entry in &mut self.entries {
            match entry {
                ChatEntry::Thinking {
                    id: block_id,
                    expanded,
                    ..
                } if block_id == id => *expanded = !*expanded,
                ChatEntry::Tool(tool) if tool.id == id => tool.expanded = !tool.expanded,
                _ => {}
            }
        }
    }

    fn cycle_block(&mut self, delta: i32) {
        let ids = self.block_ids();
        if ids.is_empty() {
            return;
        }
        let current = self
            .focused_block
            .as_ref()
            .and_then(|id| ids.iter().position(|candidate| candidate == id));
        let next = match current {
            Some(index) => (index as i32 + delta).rem_euclid(ids.len() as i32) as usize,
            None if delta < 0 => ids.len() - 1,
            None => 0,
        };
        self.focused_block = Some(ids[next].clone());
    }

    fn toggle_last_block(&mut self) {
        if let Some(id) = self.block_ids().pop() {
            self.focused_block = Some(id.clone());
            self.toggle_block(&id);
        }
    }

    fn toggle_focused_block(&mut self) {
        if let Some(id) = self.focused_block.clone() {
            self.toggle_block(&id);
        }
    }
}

pub fn approval_preview(request: &ApprovalRequest) -> Vec<String> {
    match request.tool.as_str() {
        "patch_file" => patch_preview(&request.arguments),
        "exec" => exec_preview(&request.arguments),
        _ => serde_json::to_string_pretty(&request.arguments)
            .map(|text| text.lines().map(str::to_string).collect())
            .unwrap_or_else(|_| vec![request.arguments.to_string()]),
    }
}

fn patch_preview(arguments: &Value) -> Vec<String> {
    let path = string_argument(arguments, "path").unwrap_or("?");
    let mut lines = vec![format!("patch_file {path}")];
    let search = string_argument(arguments, "search")
        .or_else(|| string_argument(arguments, "old_text"))
        .or_else(|| string_argument(arguments, "old"));
    let replace = string_argument(arguments, "replace")
        .or_else(|| string_argument(arguments, "new_text"))
        .or_else(|| string_argument(arguments, "new"));
    match (search, replace) {
        (Some(search), Some(replace)) => {
            lines.extend(search.lines().map(|line| format!("- {line}")));
            lines.extend(replace.lines().map(|line| format!("+ {line}")));
        }
        _ => {
            if let Ok(pretty) = serde_json::to_string_pretty(arguments) {
                lines.extend(pretty.lines().map(str::to_string));
            }
        }
    }
    lines
}

fn exec_preview(arguments: &Value) -> Vec<String> {
    let command = string_argument(arguments, "cmd")
        .or_else(|| string_argument(arguments, "command"))
        .unwrap_or("?");
    vec![format!("$ {command}")]
}

fn string_argument<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str)
}

fn render_tool(
    lines: &mut Vec<Line<'static>>,
    tool: &ToolBlock,
    width: usize,
    focused: Option<&str>,
) {
    let color = if focused == Some(tool.id.as_str()) {
        Color::LightBlue
    } else {
        TOOL
    };
    lines.push(border_line(width, &tool.name, '┌', '┐', color));
    let summary = tool_summary(&tool.name, &tool.arguments);
    for line in hard_wrap(&summary, width.saturating_sub(4).max(1)) {
        push_box_line(lines, &line, width, Style::default().fg(BORDER));
    }

    if tool.expanded {
        if let Ok(pretty) = serde_json::to_string_pretty(&tool.arguments) {
            push_box_line(lines, "arguments", width, Style::default().fg(TOOL));
            for line in hard_wrap(&pretty, width.saturating_sub(4).max(1)).iter().take(40) {
                push_box_line(lines, line, width, Style::default().fg(BORDER));
            }
        }
    }

    if let Some(output) = &tool.output {
        let pruned = output.text.starts_with("[Pruned:");
        let output_color = if pruned {
            WARNING
        } else if output.is_error {
            ERROR
        } else {
            ASSISTANT
        };
        let prefix = if pruned {
            ""
        } else if output.is_error {
            "[err] "
        } else {
            "[ok] "
        };
        let content_width = width
            .saturating_sub(4)
            .saturating_sub(prefix.width())
            .max(1);
        let wrapped = hard_wrap(&output.text, content_width);
        let limit = if tool.expanded { 80 } else { 2 };
        for line in wrapped.iter().take(limit) {
            let content = format!("{prefix}{line}");
            push_box_line(lines, &content, width, Style::default().fg(output_color));
        }
        if wrapped.len() > limit {
            push_box_line(
                lines,
                "... output truncated",
                width,
                Style::default().fg(BORDER),
            );
        }
    }
    if !tool.expanded {
        push_box_line(
            lines,
            "[click/Ctrl+t to expand]",
            width,
            Style::default().fg(BORDER),
        );
    }
    lines.push(border_line(width, "", '└', '┘', color));
}

fn tool_summary(name: &str, arguments: &Value) -> String {
    match name {
        "read_lines" => {
            let path = string_argument(arguments, "path").unwrap_or("?");
            let start = arguments.get("start").and_then(Value::as_u64).unwrap_or(1);
            let end = arguments.get("end").and_then(Value::as_u64).unwrap_or(start);
            format!("{path}:{start}-{end}")
        }
        "patch_file" => string_argument(arguments, "path").unwrap_or("?").to_string(),
        "exec" => format!(
            "$ {}",
            string_argument(arguments, "cmd")
                .or_else(|| string_argument(arguments, "command"))
                .unwrap_or("?")
        ),
        _ => serde_json::to_string(arguments).unwrap_or_else(|_| arguments.to_string()),
    }
}

fn push_prefixed(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    width: usize,
    prefix: &str,
    style: Style,
) {
    let content_width = width.saturating_sub(prefix.width()).max(1);
    for line in hard_wrap(text, content_width) {
        lines.push(Line::from(vec![
            Span::styled(prefix.to_string(), Style::default().fg(BORDER)),
            Span::styled(line, style),
        ]));
    }
}

fn push_box_line(lines: &mut Vec<Line<'static>>, content: &str, width: usize, style: Style) {
    if width < 4 {
        lines.push(Line::from(Span::styled(content.to_string(), style)));
        return;
    }
    let inner_width = width - 4;
    let content = truncate_width(content, inner_width);
    let padding = inner_width.saturating_sub(content.width());
    lines.push(Line::from(vec![
        Span::styled("│ ", Style::default().fg(BORDER)),
        Span::styled(content, style),
        Span::styled(
            format!("{} │", " ".repeat(padding)),
            Style::default().fg(BORDER),
        ),
    ]));
}

fn border_line(
    width: usize,
    title: &str,
    left: char,
    right: char,
    color: Color,
) -> Line<'static> {
    if width < 2 {
        return Line::from(left.to_string());
    }
    let label = if title.is_empty() {
        String::new()
    } else {
        format!(" {title} ")
    };
    let mut text = format!("{left}{label}");
    while text.width() + 1 < width {
        text.push('─');
    }
    text.push(right);
    Line::from(Span::styled(
        truncate_width(&text, width),
        Style::default().fg(color),
    ))
}

fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let expanded = raw_line.replace('\t', "    ");
        if expanded.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0usize;
        for character in expanded.chars() {
            let character_width = character.width().unwrap_or(0);
            if current_width + character_width > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            current.push(character);
            current_width += character_width;
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}

fn truncate_width(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let suffix = "…";
    let suffix_width = suffix.width();
    if width <= suffix_width {
        return suffix.to_string();
    }
    let mut output = String::new();
    let mut used = 0usize;
    for character in text.chars() {
        let next = used + character.width().unwrap_or(0);
        if next + suffix_width > width {
            break;
        }
        output.push(character);
        used = next;
    }
    output.push_str(suffix);
    output
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn streams_thinking_and_tokens_into_separate_blocks() {
        let mut app = App::new("mock", "mock", 0, None);
        app.handle_event(AgentEvent::Thinking("plan".into()));
        app.handle_event(AgentEvent::Thinking("ning".into()));
        app.handle_event(AgentEvent::TokenStream("answer".into()));
        let rendered = render_text(&app, 80);
        assert!(rendered.contains("[thinking]"));
        assert!(rendered.contains("planning"));
        assert!(rendered.contains("answer"));
    }

    #[test]
    fn approval_keys_support_allow_deny_and_session_auto() {
        let mut app = App::new("mock", "mock", 0, None);
        app.pending_approval = Some(ApprovalRequest {
            id: "call-1".into(),
            tool: "exec".into(),
            arguments: json!({"cmd": "pwd"}),
        });
        assert_eq!(
            app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE),
            Action::Approve {
                id: "call-1".into(),
                allowed: true,
            }
        );
        assert!(app.auto_approve_session);
        assert!(app.pending_approval.is_none());
    }

    #[test]
    fn double_escape_requests_cancellation() {
        let mut app = App::new("mock", "mock", 0, None);
        app.busy = true;
        assert_eq!(app.handle_key(KeyCode::Esc, KeyModifiers::NONE), Action::None);
        assert!(app.stop_warning());
        assert_eq!(app.handle_key(KeyCode::Esc, KeyModifiers::NONE), Action::Cancel);
    }

    #[test]
    fn slash_menu_filters_and_executes_selection() {
        let mut app = App::new("mock", "mock", 0, None);
        for character in "/comp".chars() {
            app.handle_key(KeyCode::Char(character), KeyModifiers::NONE);
        }
        assert!(app.slash_menu_visible());
        assert_eq!(app.slash_matches(), vec!["/compact"]);
        assert_eq!(
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE),
            Action::Submit("/compact".into())
        );
    }

    #[test]
    fn thinking_menu_respects_auto_and_explicit_effort() {
        let mut app = App::new("mock", "mock", 0, None);
        app.open_thinking();
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE),
            Action::SetThinking(Some(ThinkingEffort::Medium))
        );

        app.open_thinking();
        assert_eq!(
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE),
            Action::SetThinking(None)
        );
    }

    #[test]
    fn approval_preview_shows_patch_diff_and_exec_command() {
        let patch = ApprovalRequest {
            id: "1".into(),
            tool: "patch_file".into(),
            arguments: json!({"path": "a.txt", "search": "old", "replace": "new"}),
        };
        assert_eq!(
            approval_preview(&patch),
            vec!["patch_file a.txt", "- old", "+ new"]
        );
        let exec = ApprovalRequest {
            id: "2".into(),
            tool: "exec".into(),
            arguments: json!({"cmd": "cargo test"}),
        };
        assert_eq!(approval_preview(&exec), vec!["$ cargo test"]);
    }

    #[test]
    fn compacted_event_is_rendered_as_pruned_block() {
        let mut app = App::new("mock", "mock", 0, None);
        app.handle_event(AgentEvent::Compacted {
            summary: "short technical summary".into(),
            removed: 4,
        });
        let rendered = render_text(&app, 80);
        assert!(rendered.contains("[Pruned]"));
        assert!(rendered.contains("4 messages replaced"));
    }

    fn render_text(app: &App, width: u16) -> String {
        app.chat_lines(width)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
