use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde_json::{json, Value};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::timeout,
};

use crate::llm::{ToolCall, ToolSpec};

const MAX_READ_LINES: usize = 400;
const MAX_OUTPUT_CHARS: usize = 8_000;
const EXEC_TIMEOUT: Duration = Duration::from_secs(30);

/// Wraps a spawned child so that dropping it or hitting the timeout kills the
/// whole process tree, not just the shell. On Unix the group kill covers the
/// tree; on Windows `taskkill /T` is the portable equivalent.
struct ManagedChild {
    inner: Child,
    tree_killed: bool,
}

impl ManagedChild {
    fn new(inner: Child) -> Self {
        Self {
            inner,
            tree_killed: false,
        }
    }

    fn kill_tree(&mut self) {
        if self.tree_killed {
            return;
        }
        self.tree_killed = true;
        #[cfg(windows)]
        if let Some(pid) = self.inner.id() {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        #[cfg(not(windows))]
        let _ = self.inner.start_kill();
    }
}

impl Drop for ManagedChild {
    fn drop(&mut self) {
        self.kill_tree();
    }
}

async fn read_pipe(pipe: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut buffer = Vec::new();
    if let Some(mut pipe) = pipe {
        if pipe.read_to_end(&mut buffer).await.is_err() {
            return buffer;
        }
    }
    buffer
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    pub output: String,
    pub is_error: bool,
}

#[derive(Debug, Clone)]
pub struct ToolRegistry {
    root: PathBuf,
    max_output_chars: usize,
    exec_timeout: Duration,
    /// When skills were discovered, their summary powers the `use_skill` spec.
    skills_summary: Option<String>,
}

impl ToolRegistry {
    pub fn new(root: impl AsRef<Path>) -> Result<Self, String> {
        let root = std::fs::canonicalize(root.as_ref())
            .map_err(|error| format!("workspace {}: {error}", root.as_ref().display()))?;
        if !root.is_dir() {
            return Err(format!("workspace is not a directory: {}", root.display()));
        }
        Ok(Self {
            root,
            max_output_chars: MAX_OUTPUT_CHARS,
            exec_timeout: EXEC_TIMEOUT,
            skills_summary: None,
        })
    }

    /// Attaches the discovered skill summary so `specs()` exposes the
    /// `use_skill` contract.
    pub fn with_skill_summary(mut self, summary: impl Into<String>) -> Self {
        let summary = summary.into();
        self.skills_summary = (!summary.is_empty()).then_some(summary);
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Compact schemas: every extra description costs tokens on every model
    /// request, so contracts live in the one-line docs. Includes the
    /// `use_skill` contract when a skill summary was attached.
    pub fn specs(&self) -> Vec<ToolSpec> {
        let mut specs = Self::all_specs();
        if let Some(summary) = &self.skills_summary {
            specs.push(ToolSpec {
                name: "use_skill".into(),
                description: format!(
                    "Load a workspace skill's full instructions. Available: {summary}"
                ),
                parameters: json!({
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"],
                    "additionalProperties": false
                }),
            });
        }
        specs
    }

    /// Tool contracts restricted to the given names, for sub-agents and
    /// other restricted loops. Unknown names are skipped.
    pub fn specs_for(allowed: &[&str]) -> Vec<ToolSpec> {
        Self::all_specs()
            .into_iter()
            .filter(|spec| allowed.contains(&spec.name.as_str()))
            .collect()
    }

    fn all_specs() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "read_lines".into(),
                description: "Read a 1-based inclusive line range (max 400 lines).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "start": { "type": "integer" },
                        "end": { "type": "integer" }
                    },
                    "required": ["path", "start", "end"],
                    "additionalProperties": false
                }),
            },
            ToolSpec {
                name: "patch_file".into(),
                description: "Replace exactly one unique exact substring in a file.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string" },
                        "search": { "type": "string" },
                        "replace": { "type": "string" }
                    },
                    "required": ["path", "search", "replace"],
                    "additionalProperties": false
                }),
            },
            ToolSpec {
                name: "exec".into(),
                description: "Run a shell command in the workspace; output is capped.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": { "cmd": { "type": "string" } },
                    "required": ["cmd"],
                    "additionalProperties": false
                }),
            },
            ToolSpec {
                name: "ask_user".into(),
                description: "Ask the user one question and wait; they may pick an \
option (1, 2, ...) or type free text."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "question": { "type": "string" },
                        "options": {
                            "type": "array",
                            "items": { "type": "string" }
                        }
                    },
                    "required": ["question"],
                    "additionalProperties": false
                }),
            },
            ToolSpec {
                name: "spawn_agent".into(),
                description: "Run an isolated sub-agent on one self-contained task; it \
cannot ask questions and its final report is returned here."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "task": { "type": "string" },
                        "name": { "type": "string" },
                        "readonly": { "type": "boolean" }
                    },
                    "required": ["task"],
                    "additionalProperties": false
                }),
            },
            ToolSpec {
                name: "spawn_agents".into(),
                description: "Run 2-4 isolated sub-agents in parallel on independent tasks; \
their labeled reports are returned together."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "tasks": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "task": { "type": "string" },
                                    "name": { "type": "string" },
                                    "readonly": { "type": "boolean" }
                                },
                                "required": ["task"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["tasks"],
                    "additionalProperties": false
                }),
            },
        ]
    }

    pub async fn execute(&self, call: &ToolCall) -> ToolOutcome {
        let arguments: Value = match serde_json::from_str(&call.arguments) {
            Ok(value) => value,
            Err(error) => {
                return ToolOutcome {
                    output: format!("invalid arguments: {error}"),
                    is_error: true,
                };
            }
        };

        let result = match call.name.as_str() {
            "read_lines" => self.read_lines(&arguments).await,
            "patch_file" => self.patch_file(&arguments).await,
            "exec" => self.exec(&arguments).await,
            // Routed by the agent loop to the client; reaching this means the
            // routing was skipped.
            "ask_user" => Err("ask_user is answered by the client, not executed".into()),
            "use_skill" => Err("use_skill is resolved by the agent loop".into()),
            other => Err(format!("unknown tool: {other}")),
        };

        match result {
            Ok(output) => ToolOutcome {
                output: truncate_chars(output, self.max_output_chars),
                is_error: false,
            },
            Err(error) => ToolOutcome {
                output: truncate_chars(error, self.max_output_chars),
                is_error: true,
            },
        }
    }

    async fn read_lines(&self, arguments: &Value) -> Result<String, String> {
        let raw_path = required_str(arguments, "path")?;
        let start = required_usize(arguments, "start")?;
        let end = required_usize(arguments, "end")?;
        if start == 0 || end < start {
            return Err("start must be >= 1 and end >= start".into());
        }
        if end - start + 1 > MAX_READ_LINES {
            return Err(format!("range too large (max {MAX_READ_LINES} lines)"));
        }

        let path = self.resolve(raw_path).await?;
        let content = fs::read_to_string(&path)
            .await
            .map_err(|error| format!("{raw_path}: {error}"))?;
        let lines: Vec<&str> = content.lines().collect();
        let first = start - 1;
        if first >= lines.len() {
            return Ok(String::new());
        }
        let last = end.min(lines.len());
        Ok(lines[first..last].join("\n"))
    }

    async fn patch_file(&self, arguments: &Value) -> Result<String, String> {
        let raw_path = required_str(arguments, "path")?;
        let search = required_str(arguments, "search")?;
        let replace = required_str(arguments, "replace")?;
        if search.is_empty() {
            return Err("search must not be empty".into());
        }

        let path = self.resolve(raw_path).await?;
        let content = fs::read_to_string(&path)
            .await
            .map_err(|error| format!("{raw_path}: {error}"))?;
        let matches = content.matches(search).count();
        match matches {
            0 => return Err(format!("search not found in {raw_path}")),
            1 => {}
            count => return Err(format!("search is not unique ({count} matches in {raw_path})")),
        }
        let updated = content.replacen(search, replace, 1);
        fs::write(&path, updated)
            .await
            .map_err(|error| format!("{raw_path}: {error}"))?;
        Ok("ok".into())
    }

    async fn exec(&self, arguments: &Value) -> Result<String, String> {
        let cmd = required_str(arguments, "cmd")?;
        if cmd.trim().is_empty() {
            return Err("cmd must not be empty".into());
        }

        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd");
            command.arg("/C").arg(cmd);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sh");
            command.arg("-c").arg(cmd);
            command
        };

        #[cfg(unix)]
        command.process_group(0);
        command
            .current_dir(&self.root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command
            .spawn()
            .map_err(|error| format!("spawn failed: {error}"))?;
        let mut child = ManagedChild::new(child);
        #[cfg(unix)]
        let child_pid = child.inner.id();

        let stdout = child.inner.stdout.take();
        let stderr = child.inner.stderr.take();
        let wait = async {
            let (stdout, stderr, status) = tokio::join!(
                read_pipe(stdout),
                read_pipe(stderr),
                child.inner.wait()
            );
            (stdout, stderr, status)
        };

        let output = match timeout(self.exec_timeout, wait).await {
            Ok(output) => output,
            Err(_) => {
                #[cfg(unix)]
                if let Some(pid) = child_pid {
                    let _ = Command::new("kill")
                        .arg("-KILL")
                        .arg(format!("-{pid}"))
                        .status()
                        .await;
                }
                child.kill_tree();
                return Err(format!(
                    "exec timed out after {}s",
                    self.exec_timeout.as_secs()
                ));
            }
        };
        let (stdout, stderr, status) = output;
        let status = status.map_err(|error| format!("exec failed: {error}"))?;
        let stdout = String::from_utf8_lossy(&stdout);
        let stderr = String::from_utf8_lossy(&stderr);
        let mut text = String::new();
        if !stdout.is_empty() {
            text.push_str(&stdout);
        }
        if !stderr.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&stderr);
        }
        if status.success() {
            if text.is_empty() {
                Ok("ok".into())
            } else {
                Ok(text)
            }
        } else {
            Err(format!(
                "exit {}\n{text}",
                status.code().unwrap_or(-1)
            ))
        }
    }

    async fn resolve(&self, raw: &str) -> Result<PathBuf, String> {
        let candidate = Path::new(raw);
        let candidate = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.root.join(candidate)
        };
        let canonical = fs::canonicalize(&candidate)
            .await
            .map_err(|error| format!("{raw}: {error}"))?;
        if !canonical.starts_with(&self.root) {
            return Err(format!("path outside workspace: {raw}"));
        }
        Ok(canonical)
    }
}

fn required_str<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string argument: {key}"))
}

fn required_usize(arguments: &Value, key: &str) -> Result<usize, String> {
    arguments
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| format!("missing integer argument: {key}"))
}

fn truncate_chars(mut text: String, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text;
    }
    let cut = text
        .char_indices()
        .nth(max_chars)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    text.truncate(cut);
    text.push_str("\n[truncated]");
    text
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "pithgrid-test-{}-{stamp}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn call(name: &str, arguments: Value) -> ToolCall {
        ToolCall {
            id: "test".into(),
            name: name.into(),
            arguments: arguments.to_string(),
        }
    }

    #[tokio::test]
    async fn reads_inclusive_range() {
        let dir = TestDir::new();
        std::fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let tools = ToolRegistry::new(dir.path()).unwrap();
        let outcome = tools
            .execute(&call(
                "read_lines",
                json!({ "path": "a.txt", "start": 2, "end": 3 }),
            ))
            .await;
        assert!(!outcome.is_error);
        assert_eq!(outcome.output, "two\nthree");
    }

    #[tokio::test]
    async fn patch_requires_unique_match() {
        let dir = TestDir::new();
        std::fs::write(dir.path().join("a.txt"), "x x").unwrap();
        let tools = ToolRegistry::new(dir.path()).unwrap();
        let outcome = tools
            .execute(&call(
                "patch_file",
                json!({ "path": "a.txt", "search": "x", "replace": "y" }),
            ))
            .await;
        assert!(outcome.is_error);
        assert!(outcome.output.contains("not unique"));
    }

    #[tokio::test]
    async fn patch_replaces_once() {
        let dir = TestDir::new();
        std::fs::write(dir.path().join("a.txt"), "let x = 1;").unwrap();
        let tools = ToolRegistry::new(dir.path()).unwrap();
        let outcome = tools
            .execute(&call(
                "patch_file",
                json!({ "path": "a.txt", "search": "1", "replace": "2" }),
            ))
            .await;
        assert!(!outcome.is_error);
        assert_eq!(std::fs::read_to_string(dir.path().join("a.txt")).unwrap(), "let x = 2;");
    }

    #[tokio::test]
    async fn exec_captures_output() {
        let dir = TestDir::new();
        let tools = ToolRegistry::new(dir.path()).unwrap();
        let outcome = tools
            .execute(&call("exec", json!({ "cmd": "echo pithgrid" })))
            .await;
        assert!(!outcome.is_error);
        assert!(outcome.output.contains("pithgrid"));
    }

    #[tokio::test]
    async fn exec_nonzero_is_error() {
        let dir = TestDir::new();
        let tools = ToolRegistry::new(dir.path()).unwrap();
        let outcome = tools
            .execute(&call("exec", json!({ "cmd": "exit 3" })))
            .await;
        assert!(outcome.is_error);
        assert!(outcome.output.contains("exit 3"));
    }
}
