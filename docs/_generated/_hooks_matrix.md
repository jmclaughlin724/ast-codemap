| Agent              | Event            | Matcher                                                | Invocation                                                        | Notes                |
| ------------------ | ---------------- | ------------------------------------------------------ | ----------------------------------------------------------------- | -------------------- |
| Claude Code        | `FileChanged`    | —                                                      | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook file-changed`         | async                |
| Claude Code        | `PostToolUse`    | `Edit\|Write\|NotebookEdit\|Bash\|PowerShell\|Monitor` | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook post-edit`            | —                    |
| Claude Code        | `PostToolUse`    | `^mcp__(?!plugin_ast-codemap_ast-codemap__).*$`        | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook post-edit`            | —                    |
| Claude Code        | `PreToolUse`     | `Edit\|Write\|NotebookEdit`                            | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook pre-edit`             | —                    |
| Claude Code        | `SessionEnd`     | —                                                      | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook session-end`          | —                    |
| Claude Code        | `SessionStart`   | —                                                      | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook session-start`        | —                    |
| Claude Code        | `SessionStart`   | —                                                      | `${CLAUDE_PLUGIN_ROOT}/scripts/codemap hook history`              | async                |
| OpenAI Codex       | `PostToolUse`    | `^apply_patch$`                                        | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex post-edit`     | has `commandWindows` |
| OpenAI Codex       | `PostToolUse`    | `^Bash$`                                               | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex post-edit`     | has `commandWindows` |
| OpenAI Codex       | `PostToolUse`    | `^mcp__.*$`                                            | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex post-edit`     | has `commandWindows` |
| OpenAI Codex       | `PreToolUse`     | `^apply_patch$`                                        | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex pre-edit`      | has `commandWindows` |
| OpenAI Codex       | `SessionEnd`     | —                                                      | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex session-end`   | has `commandWindows` |
| OpenAI Codex       | `SessionStart`   | —                                                      | `"$PLUGIN_ROOT/scripts/codemap" hook --agent codex session-start` | has `commandWindows` |
| Google Antigravity | `PostToolUse`    | `edit_file`                                            | `./scripts/codemap hook --agent antigravity post-edit`            | —                    |
| Google Antigravity | `PostToolUse`    | `write_file`                                           | `./scripts/codemap hook --agent antigravity post-edit`            | —                    |
| Google Antigravity | `PostToolUse`    | `run_command`                                          | `./scripts/codemap hook --agent antigravity post-edit`            | —                    |
| Google Antigravity | `PostToolUse`    | `call_mcp_tool`                                        | `./scripts/codemap hook --agent antigravity post-edit`            | —                    |
| Google Antigravity | `PostToolUse`    | `^mcp_.*$`                                             | `./scripts/codemap hook --agent antigravity post-edit`            | —                    |
| Google Antigravity | `PostInvocation` | —                                                      | `./scripts/codemap hook --agent antigravity post-invocation`      | —                    |
| Google Antigravity | `SessionStart`   | —                                                      | `./scripts/codemap hook --agent antigravity session-start`        | —                    |
