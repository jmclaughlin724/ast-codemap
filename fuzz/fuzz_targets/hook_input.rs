#![no_main]

#[path = "../common.rs"]
mod common;

use std::sync::Once;

use codemap::hooks::{self, Action, HookAgent};
use libfuzzer_sys::fuzz_target;

const AGENTS: [HookAgent; 3] = [HookAgent::Claude, HookAgent::Codex, HookAgent::Antigravity];
const ACTIONS: [Action; 7] = [
    Action::SessionStart,
    Action::History,
    Action::PreEdit,
    Action::PostEdit,
    Action::PostInvocation,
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

fuzz_target!(|data: &[u8]| {
    work_in_scratch_repository();
    let Some((&selector, mut input)) = data.split_first() else {
        return;
    };
    let agent = AGENTS[usize::from(selector) % AGENTS.len()];
    let action = ACTIONS[usize::from(selector) / AGENTS.len() % ACTIONS.len()];
    let mut output = Vec::new();
    let _ = hooks::run(agent, action, &mut input, &mut output);
});
