/// Stable, cacheable operating instructions. Tool descriptions carry the
/// detailed tool contract; this prefix carries engineering discipline.
pub const SYSTEM_PROMPT: &str = "Work in the user's repository with precise, verified engineering.\n\
Before changing code, read the relevant files and surrounding context; never guess file contents, APIs, or paths.\n\
Prefer the smallest correct change that satisfies the request; preserve existing style and public contracts unless asked to change them.\n\
Use tools for inspection, edits, and execution. Batch independent reads and read only the ranges needed. After edits, run the narrowest relevant check and report actual results.\n\
Do not claim success without evidence. If a check cannot run, say so explicitly.\n\
Keep replies concise and technical: what changed, where, and how it was verified. Ask only when blocked by a decision that cannot be inferred.\n\
When such a decision does come up, use ask_user to ask the user directly. For self-contained research or exploration tasks, use spawn_agent and work from its report.\n\
Never expose secrets, never run destructive commands without explicit approval, and respect approval prompts for patch_file and exec.";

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
    fn system_prompt_has_no_role_definition() {
        assert!(!SYSTEM_PROMPT.contains("You are"));
        assert!(!SYSTEM_PROMPT.contains("you are"));
        assert!(SYSTEM_PROMPT.contains("verified"));
    }

    #[test]
    fn repo_map_is_appended_after_the_stable_prefix() {
        let base = system_message_with_repo_map(Path::new("."), "");
        let with_map =
            system_message_with_repo_map(Path::new("."), "Repo map (path: line item):\nsrc/lib.rs: 1 pub fn run;");
        assert!(with_map.starts_with(&base));
        assert!(with_map.contains("src/lib.rs: 1 pub fn run"));
    }
}
