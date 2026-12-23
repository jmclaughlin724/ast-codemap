#![no_main]

#[path = "../common.rs"]
mod common;

use std::sync::Once;

use codemap::hooks::{self, Action, HookAgent};
use libfuzzer_sys::fuzz_target;

const AGENTS: [HookAgent; 4] = [
    HookAgent::Claude,
    HookAgent::Codex,
    HookAgent::Antigravity,
    HookAgent::Hermes,
];
const ACTIONS: [Action; 19] = [
    Action::SessionStart,
    Action::History,
    Action::UserPromptSubmit,
    Action::UserPromptExpansion,
    Action::SubagentStart,
    Action::PreInvocation,
    Action::PreEdit,
    Action::PreSkillShellCommand,
    Action::PostEdit,
    Action::PostToolUseFailure,
    Action::PostToolBatch,
    Action::PostInvocation,
    Action::PreCompact,
    Action::PostCompact,
    Action::CwdChanged,
    Action::DirectoryAdded,
    Action::ConfigChange,
    Action::FileChanged,
    Action::SessionEnd,
];

fn work_in_scratch_repository() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = common::scratch_dir("hook-input");
        let git_dir = dir.join(".git");
        common::or_exit(
            std::fs::create_dir_all(git_dir.join("objects")),
            "creating scratch .git/objects",
        );
        common::or_exit(
            std::fs::create_dir_all(git_dir.join("refs").join("heads")),
            "creating scratch .git/refs/heads",
        );
        common::or_exit(
            std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n"),
            "writing scratch .git/HEAD",
        );
        common::or_exit(
            std::fs::write(dir.join(".codemap.toml"), "exclude = []\n"),
            "writing scratch .codemap.toml",
        );
        common::or_exit(
            std::env::set_current_dir(&dir),
            "entering the scratch repository",
        );
    });
}

fuzz_target!(|data: &[u8]| -> libfuzzer_sys::Corpus {
    work_in_scratch_repository();
    let Some((&selector, mut input)) = data.split_first() else {
        return libfuzzer_sys::Corpus::Reject;
    };
    let agent = AGENTS[usize::from(selector) % AGENTS.len()];
    let action = ACTIONS[usize::from(selector) / AGENTS.len() % ACTIONS.len()];
    let mut output = Vec::new();
    match hooks::run(agent, action, &mut input, &mut output) {
        Ok(_) => libfuzzer_sys::Corpus::Keep,
        Err(error) => {
            if let Some(io) = error.downcast_ref::<std::io::Error>() {
                common::or_exit(Err::<(), _>(io), "running the fuzz hook");
            }
            std::hint::black_box(error);
            libfuzzer_sys::Corpus::Reject
        }
    }
});
