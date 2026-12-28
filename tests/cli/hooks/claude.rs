mod delivery;
mod lifecycle;
mod post_edit;
mod pre_edit;

#[path = "../../../benches/batch.rs"]
mod batch;

use codemap::generated::claude_code_hooks::SyncHookJsonOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;

fn post_diagnostic(reply: SyncHookJsonOutput) -> Option<String> {
    assert!(reply.decision.is_none() && reply.reason.is_none());
    match reply.hook_specific_output? {
        SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(post) => {
            post.additional_context
        }
        _ => None,
    }
}
