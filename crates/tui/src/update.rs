use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use reqwest::Client;
use semver::Version;
use serde::Deserialize;

const PACKAGE: &str = "pithgrid";
const CRATES_API: &str = "https://crates.io/api/v1/crates/pithgrid";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub current: Version,
    pub latest: Version,
}

impl UpdateInfo {
    pub fn available(&self) -> bool {
        self.latest > self.current
    }
}

#[derive(Debug, Deserialize)]
struct CrateResponse {
    #[serde(rename = "crate")]
    info: CrateInfo,
}

#[derive(Debug, Deserialize)]
struct CrateInfo {
    max_stable_version: Option<String>,
    newest_version: Option<String>,
}

pub async fn check() -> Result<UpdateInfo, String> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| error.to_string())?;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(format!("{PACKAGE}/{current}"))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(CRATES_API)
        .send()
        .await
        .map_err(|error| format!("update check failed: {error}"))?
        .error_for_status()
        .map_err(|error| format!("update check failed: {error}"))?;
    let body: CrateResponse = response.json().await.map_err(|error| error.to_string())?;
    let latest = body
        .info
        .max_stable_version
        .or(body.info.newest_version)
        .ok_or_else(|| "crates.io returned no release version".to_string())?;
    let latest = Version::parse(&latest).map_err(|error| error.to_string())?;
    Ok(UpdateInfo { current, latest })
}

pub async fn install(latest: &Version) -> Result<PathBuf, String> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_nanos();
    let root = env::temp_dir().join(format!("pithgrid-update-{}-{unique}", std::process::id()));
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = tokio::process::Command::new(cargo)
        .args([
            "install",
            PACKAGE,
            "--version",
            latest.to_string().as_str(),
            "--locked",
            "--force",
            "--root",
            root.to_string_lossy().as_ref(),
        ])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| format!("cargo install failed: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .trim()
            .lines()
            .last()
            .unwrap_or("unknown cargo error");
        let _ = fs::remove_dir_all(&root);
        return Err(format!("update install failed: {detail}"));
    }
    Ok(root)
}

pub fn schedule_apply(root: &Path) -> Result<(), String> {
    let current = env::current_exe().map_err(|error| error.to_string())?;
    let pid = std::process::id();
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    let mut command = Command::new(executable);
    command
        .arg("--apply-update")
        .arg(root)
        .arg(pid.to_string())
        .arg(&current)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    command.spawn().map_err(|error| error.to_string())?;
    Ok(())
}

pub fn maybe_apply_from_args() -> bool {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 5 || args[1] != "--apply-update" {
        return false;
    }
    let root = PathBuf::from(&args[2]);
    let Some(pid) = args[3].to_str().and_then(|value| value.parse::<u32>().ok()) else {
        return true;
    };
    let current = PathBuf::from(&args[4]);
    if let Err(error) = apply(&root, pid, &current) {
        eprintln!("pithgrid update could not be applied: {error}");
        std::process::exit(1);
    }
    true
}

fn apply(root: &Path, pid: u32, current: &Path) -> Result<(), String> {
    wait_for_exit(pid)?;
    let directory = current
        .parent()
        .ok_or_else(|| "cannot locate the installed binary directory".to_string())?;
    for name in ["pithgrid", "pith"] {
        let source = root.join("bin").join(executable(name));
        if !source.is_file() {
            continue;
        }
        let target = directory.join(executable(name));
        fs::copy(&source, &target).map_err(|error| error.to_string())?;
    }
    fs::remove_dir_all(root).map_err(|error| error.to_string())?;
    Ok(())
}

fn wait_for_exit(pid: u32) -> Result<(), String> {
    loop {
        if !process_alive(pid) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output();
        output
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|text| {
                text.lines()
                    .any(|line| line.split_whitespace().nth(1) == Some(pid.to_string().as_str()))
            })
            .unwrap_or(false)
    }
}

fn executable(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_release_is_available() {
        let info = UpdateInfo {
            current: Version::new(0, 1, 0),
            latest: Version::new(0, 2, 0),
        };
        assert!(info.available());
    }

    #[test]
    fn current_release_is_not_available_as_an_update() {
        let info = UpdateInfo {
            current: Version::new(0, 1, 0),
            latest: Version::new(0, 1, 0),
        };
        assert!(!info.available());
    }
}
