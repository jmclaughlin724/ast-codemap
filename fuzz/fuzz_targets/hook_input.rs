#![no_main]

#[path = "../common.rs"]
mod common;

use std::sync::Once;

use codemap::hooks::{self, Action, HookAgent};
use libfuzzer_sys::fuzz_target;

const AGENTS: [HookAgent; 3] = [HookAgent::Claude, HookAgent::Codex, HookAgent::Antigravity];
const ACTIONS: [Action; 6] = [
    Action::SessionStart,
    Action::History,
    Action::PreEdit,
    Action::PostEdit,
    Action::FileChanged,
    Action::SessionEnd,
];

fn work_outside_any_repository() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        common::or_exit(
            std::env::set_current_dir(common::scratch_dir("hook-input")),
            "entering the scratch directory",
        );
    });
}

fuzz_target!(|data: &[u8]| {
    work_outside_any_repository();
    let Some((&selector, mut input)) = data.split_first() else {
        return;
    };
    let agent = AGENTS[usize::from(selector) % AGENTS.len()];
    let action = ACTIONS[usize::from(selector) / AGENTS.len() % ACTIONS.len()];
    let mut output = Vec::new();
    let _ = hooks::run(agent, action, &mut input, &mut output);
});
