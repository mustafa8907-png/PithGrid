mod app;
mod input;
mod providers;
mod terminal;
mod ui;

use std::{env, path::PathBuf, sync::Arc};

use app::{Action, App};
use crossterm::event::{Event, EventStream, KeyEventKind, MouseEventKind, MouseButton};
use futures_util::StreamExt;
use pithgrid_core::{
    Agent, AgentConfig, AgentEvent, ChatMessage, LlmProvider, MockProvider, Pricing, RepoMap,
    Session, SessionManager, ThinkingEffort, UserCommand,
};
use providers::Connection;
use ratatui::{backend::CrosstermBackend, Terminal, TerminalOptions, Viewport};
use tokio::sync::mpsc;

/// Rows the client occupies inside the current terminal. Everything above
/// stays in the scrollback history.
const INLINE_HEIGHT: u16 = 22;

const HELP: &str = "PithGrid TUI commands:\n\
  /about      show version and workspace information\n\
  /new        start a fresh session\n\
  /sessions   list and resume saved sessions\n\
  /compact    summarize and compact the conversation\n\
  /help       show this help\n\
  /model      connect a provider and choose a model\n\
  /thinking   select thinking effort (Auto/Low/Medium/High)\n\
  /quit       exit (also /q)\n\
  \n\
  Enter sends; Shift+Enter inserts a newline.\n\
  Shift+Tab switches the permission mode; ? lists shortcuts.\n\
  PgUp/PgDn or mouse wheel scroll the chat.\n\
  Click a tool/thinking block, or press Ctrl+t, to expand it.\n\
  Press Esc once, then Esc again, to stop the active model.\n\
  Approvals: Y/E allow, N/H deny, A auto-approve this session.\n\
  Ctrl+C, or Esc on an empty prompt, exits PithGrid.";

#[derive(Debug, Clone, Copy)]
struct Options {
    mock: bool,
    auto_approve: bool,
    resume: bool,
    session: bool,
}

struct AgentHandle {
    command_tx: mpsc::Sender<UserCommand>,
    event_rx: mpsc::Receiver<AgentEvent>,
    task: tokio::task::JoinHandle<()>,
}

struct Runtime {
    workspace: PathBuf,
    config: AgentConfig,
    session: Option<Session>,
    connection: Option<Connection>,
    thinking_effort: Option<ThinkingEffort>,
    sessions_enabled: bool,
    agent: AgentHandle,
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = match parse_args() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("error: {error}\n");
            print_help();
            return Ok(());
        }
    };

    let workspace = env::current_dir()?;
    let connection = if options.mock {
        None
    } else {
        Connection::from_env()
    };
    let provider: Arc<dyn LlmProvider> = if options.mock {
        Arc::new(MockProvider::new())
    } else {
        pithgrid_core::providers::from_env()?
    };

    let mut config = AgentConfig::new(&workspace);
    config.auto_approve = options.auto_approve;
    config.max_steps = env_usize("PITHGRID_MAX_STEPS", 12)?.max(1);
    config.prune_after_turns =
        env_usize("PITHGRID_PRUNE_AFTER_TURNS", config.prune_after_turns)?.max(1);
    config.prune_min_chars = env_usize("PITHGRID_PRUNE_MIN_CHARS", config.prune_min_chars)?;
    config.repo_map_tokens = env_usize("PITHGRID_REPO_MAP_TOKENS", config.repo_map_tokens)?;
    let input_price = env_f64("PITHGRID_INPUT_PRICE", 0.0)?;
    let output_price = env_f64("PITHGRID_OUTPUT_PRICE", 0.0)?;
    config.pricing = Pricing {
        input_per_million: input_price,
        output_per_million: output_price,
        cache_read_per_million: env_f64("PITHGRID_CACHE_READ_PRICE", input_price * 0.1)?,
        cache_write_per_million: env_f64("PITHGRID_CACHE_WRITE_PRICE", input_price * 1.25)?,
    };

    let (session, history, session_notice) = if options.session {
        let manager = SessionManager::new(&workspace);
        if options.resume {
            match manager.latest_with_messages()? {
                Some((session, messages)) => {
                    let notice = format!(
                        "resumed session {} ({} messages)",
                        session.id(),
                        messages.len()
                    );
                    (Some(session), messages, notice)
                }
                None => {
                    let session = manager.create()?;
                    let notice = format!("no previous session; started {}", session.id());
                    (Some(session), Vec::new(), notice)
                }
            }
        } else {
            let session = manager.create()?;
            let notice = format!("started session {}", session.id());
            (Some(session), Vec::new(), notice)
        }
    } else {
        if options.resume {
            eprintln!("warning: --resume ignored because sessions are disabled");
        }
        (None, Vec::new(), "session recording disabled".to_string())
    };

    let repo_map_tokens = RepoMap::build(&workspace, config.repo_map_tokens).estimated_tokens();
    let provider_name = connection
        .as_ref()
        .map(|connection| connection.name.clone())
        .unwrap_or_else(|| provider.name().to_string());
    let provider_model = provider.model().to_string();
    let session_id = session.as_ref().map(|session| session.id().to_string());
    let history_for_agent = history.clone();
    let thinking_effort = connection.as_ref().and_then(|connection| connection.thinking_effort);
    let agent = spawn_agent(&config, provider, session.clone(), history_for_agent);
    let mut runtime = Runtime {
        workspace,
        config,
        session,
        connection,
        thinking_effort,
        sessions_enabled: options.session,
        agent,
    };

    let mut app = App::new(
        provider_name,
        provider_model,
        repo_map_tokens,
        session_id,
    );
    app.auto_approve_session = options.auto_approve;
    app.workspace = runtime.workspace.display().to_string();
    app.set_thinking_effort(runtime.thinking_effort);
    app.restore_history(&history);
    app.push_notice(session_notice);
    app.push_notice("PithGrid ready. Type / for commands, ? for shortcuts.");
    app.context_window = env_usize("PITHGRID_CONTEXT_WINDOW", app.context_window)?;

    let (fetch_tx, mut fetch_rx) = mpsc::channel::<Result<Vec<String>, String>>(1);
    terminal::install_panic_hook();
    // Inline viewport: the UI takes over the rows below the cursor and never
    // touches the alternate screen, so the shell history above survives.
    let _terminal_guard = terminal::TerminalGuard::enter()?;
    let mut terminal = Terminal::with_options(
        CrosstermBackend::new(std::io::stdout()),
        TerminalOptions {
            viewport: Viewport::Inline(INLINE_HEIGHT),
        },
    )?;
    let mut key_events = EventStream::new();
    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(120));

    loop {
        terminal.draw(|frame| {
            terminal::record_viewport_bottom(frame.area().bottom());
            ui::draw(frame, &mut app);
        })?;
        tokio::select! {
            biased;
            terminal_event = key_events.next() => {
                let Some(terminal_event) = terminal_event else {
                    return Err("terminal event stream closed".into());
                };
                match terminal_event? {
                    Event::Key(key) => {
                        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                            continue;
                        }
                        let action = app.handle_key(key.code, key.modifiers);
                        if handle_action(action, &mut app, &mut runtime, &fetch_tx).await? {
                            break;
                        }
                    }
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            let action = app.handle_mouse_click(mouse.column, mouse.row);
                            if handle_action(action, &mut app, &mut runtime, &fetch_tx).await? {
                                break;
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            if app.modal_area.contains((mouse.column, mouse.row).into()) {
                                app.scroll_overlay(-1);
                            } else if app.inspector_area.contains((mouse.column, mouse.row).into()) {
                                app.scroll_inspector(-3);
                            } else {
                                app.scroll_chat(-3);
                            }
                        }
                        MouseEventKind::ScrollDown => {
                            if app.modal_area.contains((mouse.column, mouse.row).into()) {
                                app.scroll_overlay(1);
                            } else if app.inspector_area.contains((mouse.column, mouse.row).into()) {
                                app.scroll_inspector(3);
                            } else {
                                app.scroll_chat(3);
                            }
                        }
                        _ => {}
                    },
                    Event::Paste(text) => app.handle_paste(&text),
                    Event::Resize(_, _) | Event::FocusGained | Event::FocusLost => {}
                }
            }
            agent_event = runtime.agent.event_rx.recv() => {
                let Some(agent_event) = agent_event else {
                    app.push_notice("agent channel closed");
                    break;
                };
                app.handle_event(agent_event);
                if let Some(request) = app.pending_approval.take() {
                    if app.auto_approves(&request.tool) {
                        runtime
                            .agent
                            .command_tx
                            .send(UserCommand::Approve {
                                id: request.id,
                                allowed: true,
                            })
                            .await?;
                    } else {
                        app.pending_approval = Some(request);
                    }
                }
            }
            fetch_result = fetch_rx.recv() => {
                if let Some(result) = fetch_result {
                    app.finish_model_fetch(result);
                }
            }
            _ = ticker.tick() => app.tick(),
        }
    }

    let _ = runtime.agent.command_tx.send(UserCommand::Quit).await;
    runtime.agent.task.abort();
    terminal.show_cursor()?;
    Ok(())
}

async fn handle_action(
    action: Action,
    app: &mut App,
    runtime: &mut Runtime,
    fetch_tx: &mpsc::Sender<Result<Vec<String>, String>>,
) -> Result<bool, Box<dyn std::error::Error>> {
    match action {
        Action::None => {}
        Action::Quit => {
            let _ = runtime.agent.command_tx.send(UserCommand::Quit).await;
            return Ok(true);
        }
        Action::Cancel => {
            app.push_notice("stop requested");
            let _ = runtime.agent.command_tx.send(UserCommand::Cancel).await;
        }
        Action::Submit(text) => {
            if submit_command(text, app, runtime, fetch_tx).await? {
                return Ok(true);
            }
        }
        Action::Approve { id, allowed } => {
            runtime
                .agent
                .command_tx
                .send(UserCommand::Approve { id, allowed })
                .await?;
        }
        Action::Scroll(delta) => app.scroll_chat(delta),
        Action::FetchModels(connection) => {
            let tx = fetch_tx.clone();
            tokio::spawn(async move {
                let _ = tx.send(connection.fetch_models().await).await;
            });
        }
        Action::SetThinking(effort) => {
            runtime.thinking_effort = effort;
            app.set_thinking_effort(effort);
            if let Some(mut connection) = runtime.connection.clone() {
                connection.thinking_effort = effort;
                switch_provider(app, runtime, connection).await?;
            }
            let label = match effort {
                Some(ThinkingEffort::Low) => "low",
                Some(ThinkingEffort::Medium) => "medium",
                Some(ThinkingEffort::High) => "high",
                None => "auto (provider default)",
            };
            app.push_notice(format!("thinking effort: {label}"));
        }
        Action::ConnectProvider(connection) => {
            switch_provider(app, runtime, connection).await?;
        }
        Action::ResumeSession(id) => {
            resume_session(app, runtime, &id).await?;
        }
    }
    Ok(false)
}

async fn submit_command(
    text: String,
    app: &mut App,
    runtime: &mut Runtime,
    fetch_tx: &mpsc::Sender<Result<Vec<String>, String>>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(false);
    }
    match text {
        "/quit" | "/q" => {
            let _ = runtime.agent.command_tx.send(UserCommand::Quit).await;
            return Ok(true);
        }
        "/help" => app.push_notice(HELP),
        "/about" => app.push_notice(format!(
            "PithGrid CLI v{}\nWorkspace: {}\nProvider: {}\nModel: {}\nRepo map: {} tok",
            env!("CARGO_PKG_VERSION"),
            runtime.workspace.display(),
            app.provider,
            app.model,
            app.repo_map_tokens
        )),
        "/model" | "/models" => {
            if let Some(connection) = runtime.connection.clone() {
                app.start_model_fetch(connection.clone());
                let tx = fetch_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(connection.fetch_models().await).await;
                });
            } else {
                app.open_models();
            }
        }
        "/thinking" => app.open_thinking(),
        "/sessions" => {
            let manager = SessionManager::new(&runtime.workspace);
            let mut ids: Vec<String> = manager
                .list()?
                .into_iter()
                .map(|session| session.id().to_string())
                .collect();
            ids.reverse();
            app.open_sessions(ids);
        }
        "/new" => {
            new_session(app, runtime).await?;
        }
        "/compact" => {
            app.push_notice("[compact] summarizing the conversation...");
            app.busy = true;
            runtime
                .agent
                .command_tx
                .send(UserCommand::Compact)
                .await?;
        }
        other if other.starts_with('/') => {
            app.push_notice("unknown command; type /help");
        }
        prompt => {
            app.push_user(prompt.to_string());
            runtime
                .agent
                .command_tx
                .send(UserCommand::Prompt(prompt.to_string()))
                .await?;
        }
    }
    Ok(false)
}

async fn new_session(
    app: &mut App,
    runtime: &mut Runtime,
) -> Result<(), Box<dyn std::error::Error>> {
    let session = if runtime.sessions_enabled {
        Some(SessionManager::new(&runtime.workspace).create()?)
    } else {
        None
    };
    let notice = session
        .as_ref()
        .map(|session| format!("started session {}", session.id()))
        .unwrap_or_else(|| "started a new in-memory session".to_string());
    app.reset_chat();
    let connection = runtime.connection.clone();
    restart_agent(app, runtime, connection, session, Vec::new()).await?;
    app.push_notice(notice);
    Ok(())
}

async fn resume_session(
    app: &mut App,
    runtime: &mut Runtime,
    id: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let manager = SessionManager::new(&runtime.workspace);
    let session = manager
        .list()?
        .into_iter()
        .find(|session| session.id() == id)
        .ok_or_else(|| format!("session not found: {id}"))?;
    let history = session.messages()?;
    let notice = format!("resumed session {} ({} messages)", session.id(), history.len());
    app.reset_chat();
    let connection = runtime.connection.clone();
    restart_agent(app, runtime, connection, Some(session), history).await?;
    app.push_notice(notice);
    Ok(())
}

async fn switch_provider(
    app: &mut App,
    runtime: &mut Runtime,
    connection: Connection,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut connection = connection;
    connection.thinking_effort = runtime.thinking_effort;
    if let Err(error) = connection.provider() {
        app.push_notice(format!("provider connection failed: {error}"));
        return Ok(());
    }
    let history = runtime
        .session
        .as_ref()
        .map(|session| session.messages())
        .transpose()?
        .unwrap_or_default();
    app.reset_chat();
    let session = runtime.session.clone();
    restart_agent(app, runtime, Some(connection), session, history).await?;
    app.push_notice("provider/model connected");
    Ok(())
}

async fn restart_agent(
    app: &mut App,
    runtime: &mut Runtime,
    connection: Option<Connection>,
    session: Option<Session>,
    history: Vec<ChatMessage>,
) -> Result<(), Box<dyn std::error::Error>> {
    let provider: Arc<dyn LlmProvider> = match &connection {
        Some(connection) => connection.provider()?,
        None => Arc::new(MockProvider::new()),
    };
    let provider_name = connection
        .as_ref()
        .map(|connection| connection.name.clone())
        .unwrap_or_else(|| provider.name().to_string());
    let provider_model = provider.model().to_string();
    let session_id = session.as_ref().map(|session| session.id().to_string());
    let history_for_agent = history.clone();

    let _ = runtime.agent.command_tx.send(UserCommand::Quit).await;
    runtime.agent.task.abort();
    runtime.agent = spawn_agent(
        &runtime.config,
        provider,
        session.clone(),
        history_for_agent,
    );
    runtime.session = session;
    runtime.connection = connection;
    app.set_provider(provider_name, provider_model, session_id);
    app.restore_history(&history);
    Ok(())
}

fn spawn_agent(
    config: &AgentConfig,
    provider: Arc<dyn LlmProvider>,
    session: Option<Session>,
    history: Vec<ChatMessage>,
) -> AgentHandle {
    let agent = Agent::new(provider, config.clone()).expect("agent configuration must be valid");
    let (command_tx, command_rx) = mpsc::channel::<UserCommand>(32);
    let (event_tx, event_rx) = mpsc::channel::<AgentEvent>(256);
    let task = tokio::spawn(async move {
        if let Err(error) = agent
            .run_with_session(command_rx, event_tx, session, history)
            .await
        {
            eprintln!("[agent stopped] {error}");
        }
    });
    AgentHandle {
        command_tx,
        event_rx,
        task,
    }
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options {
        mock: false,
        auto_approve: false,
        resume: false,
        session: true,
    };
    for argument in env::args().skip(1) {
        match argument.as_str() {
            "--mock" => options.mock = true,
            "--yes" | "-y" => options.auto_approve = true,
            "--resume" => options.resume = true,
            "--no-session" => options.session = false,
            "--help" | "-h" => {
                print_help();
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(options)
}

fn print_help() {
    println!(
        "PithGrid TUI\n\
         \n\
         usage: pith [--mock] [--yes] [--resume] [--no-session]\n\
         \n\
         --mock        offline mock provider (no API key, no network)\n\
         --yes         auto-approve patch_file and exec\n\
         --resume      load the newest .pithgrid/sessions/*.jsonl transcript\n\
         --no-session  disable transcript recording\n\
         \n\
         env: PITHGRID_PROVIDER=openai|anthropic|gemini|mock\n\
              PITHGRID_INPUT_PRICE / PITHGRID_OUTPUT_PRICE (USD per 1M tokens)\n\
              PITHGRID_CACHE_READ_PRICE / PITHGRID_CACHE_WRITE_PRICE\n\
              PITHGRID_CONTEXT_WINDOW (tokens, drives the ctx gauge)\n\
              PITHGRID_PRUNE_AFTER_TURNS, PITHGRID_PRUNE_MIN_CHARS\n\
              PITHGRID_REPO_MAP_TOKENS (0 disables the repo map)\n\
             PITHGRID_THINKING_EFFORT=auto|low|medium|high\n\
         \n\
         commands: /about, /new, /sessions, /compact, /help, /model, /thinking, /quit, /q\n\
         approvals: y/e allow, n/h deny, a auto; double Esc stops the model"
    );
}

fn env_usize(name: &str, default: usize) -> Result<usize, String> {
    let Some(value) = env::var(name).ok() else {
        return Ok(default);
    };
    value
        .trim()
        .parse()
        .map_err(|_| format!("{name} must be a non-negative integer"))
}

fn env_f64(name: &str, default: f64) -> Result<f64, String> {
    let Some(value) = env::var(name).ok() else {
        return Ok(default);
    };
    value
        .trim()
        .parse::<f64>()
        .map_err(|_| format!("{name} must be a number"))
        .and_then(|value| {
            if value.is_finite() && value >= 0.0 {
                Ok(value)
            } else {
                Err(format!("{name} must be a finite non-negative number"))
            }
        })
}
