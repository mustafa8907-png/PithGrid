/// Deliberately short: tool descriptions carry the detailed contract.
pub const SYSTEM_PROMPT: &str = "You are a coding agent. Inspect before editing; never invent file contents. Use tools, then reply tersely with what changed and how it was checked.";

/// Builds the stable system prefix. The repo map is appended only when it has
/// content; it is built once per session so the prefix remains cacheable.
pub fn system_message_with_repo_map(workspace: &std::path::Path, repo_map: &str) -> String {
    let mut prompt = format!(
        "{SYSTEM_PROMPT}\nWorkspace: {} (relative tool paths resolve there).",
        workspace.display()
    );
    if !repo_map.is_empty() {
        prompt.push_str(
            "\nUse the repo map to choose files; read only the ranges you need.\n\n",
        );
        prompt.push_str(repo_map);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn repo_map_is_appended_after_the_stable_prefix() {
        let base = system_message_with_repo_map(Path::new("."), "");
        let with_map =
            system_message_with_repo_map(Path::new("."), "Repo map (path: line item):\nsrc/lib.rs: 1 pub fn run;");
        assert!(with_map.starts_with(&base));
        assert!(with_map.contains("src/lib.rs: 1 pub fn run"));
    }
}
