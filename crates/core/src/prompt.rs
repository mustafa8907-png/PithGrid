/// Stable, cacheable operating instructions. Tool descriptions carry the
/// detailed tool contract; this prefix carries engineering discipline and
/// names the tools so the model picks the right one.
pub const SYSTEM_PROMPT: &str = "Work in the user's repository with precise, verified engineering.\n\
Before changing code, read the relevant files and surrounding context with read_lines; never guess file contents, APIs, or paths.\n\
Prefer the smallest correct change that satisfies the request; preserve existing style and public contracts unless asked to change them.\n\
Use exec for inspection and checks, patch_file for edits. Batch independent reads and read only the ranges needed. After edits, run the narrowest relevant check with exec and report actual results.\n\
Do not claim success without evidence. If a check cannot run, say so explicitly.\n\
Keep replies concise and technical: what changed, where, and how it was verified. Ask only when blocked by a decision that cannot be inferred.\n\
When such a decision does come up, use ask_user to ask the user directly: one question, optional options; their answer comes back as the tool result.\n\
For self-contained research or exploration tasks, use spawn_agent (one task) or spawn_agents (2-4 independent tasks in parallel) and work from the returned reports; sub-agents cannot ask questions or wait for approvals.\n\
When workspace skills exist, use_skill loads their full instructions; discovered instruction files (AGENTS.md and similar) are already in this prompt.\n\
Never expose secrets, never run destructive commands without explicit approval, and respect approval prompts for patch_file and exec.";

/// Builds the stable system prefix. The repo map is appended only when it has
/// content; it is built once per session so the prefix remains cacheable.
/// `instructions` carries discovered workspace instruction files
/// (AGENTS.md, CLAUDE.md, .cursorrules).
pub fn system_message_with_repo_map(
    workspace: &std::path::Path,
    repo_map: &str,
    instructions: &str,
) -> String {
    let mut prompt = format!(
        "{SYSTEM_PROMPT}\nWorkspace: {} (relative tool paths resolve there).",
        workspace.display()
    );
    if !instructions.is_empty() {
        prompt.push_str("\n\n# Workspace instructions\n");
        prompt.push_str(instructions);
    }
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
        let base = system_message_with_repo_map(Path::new("."), "", "");
        let with_map = system_message_with_repo_map(
            Path::new("."),
            "Repo map (path: line item):\nsrc/lib.rs: 1 pub fn run;",
            "",
        );
        assert!(with_map.starts_with(&base));
        assert!(with_map.contains("src/lib.rs: 1 pub fn run"));
    }

    #[test]
    fn instructions_land_between_prompt_and_repo_map() {
        let prompt = system_message_with_repo_map(Path::new("."), "MAP", "run cargo fmt");
        assert!(prompt.contains("# Workspace instructions\nrun cargo fmt"));
        assert!(prompt.ends_with("MAP"));
    }
}
