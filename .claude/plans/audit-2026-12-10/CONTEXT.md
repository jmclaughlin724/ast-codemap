# Context

The facts this plan depends on were gathered on 2026-12-10 at commit `1a9f62a`. Line numbers refer to that commit; tasks cite symbols.

Each fact carries one of two marks:

- **read**: the planning session read the line, ran the command or fetched the page itself.
- **checker**: one of three read-only checkers quoted the line while it tried to refute the claim. The planning session did not re-read it. Confirm it before acting.

Earlier sessions' handoffs, plan statuses and recorded decisions are not sources (user, 2026-12-10, START-HERE.md "Authority"). Where a fact below repeats one of them, it was re-derived.

## Source batches

The user pasted five batches on 2026-12-10. They are named here by their opening text.

| Batch | Opening text                                                                                          | Handoffs                                                                                                                             | Plan                                |
| ----- | ----------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------- |
| A     | "I've checked every path, command and line these handoffs name. Here are the five handoffs"           | 1 Hermes, 2 push, 3 plan files, 4 busy-machine timings, 5 FTS5                                                                       | this plan                           |
| B     | "Seven handoffs are below, one per finding" (with the `scripts/release.mts` correction)               | 1 launcher, 2 Hermes, 3 Codex and Antigravity MCP hooks, 4 push, 5 plan statuses, 6 project hooks and rules, 7 oracle and benchmarks | this plan                           |
| C     | "Shared part (paste first)" and H0–H9                                                                 | the `~/.claude` hook suite                                                                                                           | `~/.claude/plans/hook-corrections/` |
| D     | "I'll write seven cold-start prompts"                                                                 | 1 Hermes, 2 plan files, 3 release gate and FTS5, 4 `assert!`, 5 `flow` test, 6 push, 7 timings                                       | this plan                           |
| E     | "I'll write one handoff per verified finding" (handoffs 1–7, then 8–21 and corrections to 1, 3 and 6) | see START-HERE.md, "Approval trace"                                                                                                  | this plan                           |

## State on 2026-12-10

- `master` at `1a9f62a`, clean; `git rev-list --left-right --count origin/master...master` printed `0 1` (read).
- Last CI run: `48454908154` on `1cbfedd`, `success` (read, `gh run list`).
- Latest release and tag `v0.3.1`; `cargo search ast-codemap` shows `0.3.1` (read). `Cargo.toml`, the three plugin manifests and `server.json` say `0.4.0` (read).
- `uptime`: load averages `1.92 3.79 8.99` on `14` cores at 17:57 local, with three checker agents running (read).
- `agy usage`: Gemini models weekly `0%` until `2026-12-13T04:37:44Z`; Claude and GPT models weekly `0%` until `2026-12-14T16:10:02Z` (read).

## Upstream sources read on 2026-12-10

- Claude Code `hooks.md` (read, fetched): `PostToolUse` runs "After a tool call succeeds"; `PostToolUseFailure` "Runs when a tool that started executing fails", and `additionalContext` is its only event-specific output. Stop input: "The `stop_hook_active` field is `true` when Claude Code is already continuing as a result of a stop hook. Check this value or process the transcript to avoid blocking on a condition that will never resolve." Matchers: letters, digits, `_`, `-`, spaces, `,` and `|` form an exact list; anything else is an unanchored JavaScript regular expression. Plugin MCP tools are named `mcp__plugin_<plugin-name>_<server-name>__<tool>`.
- Claude Code `sandboxing.md`, "Protected paths" (read, fetched): in the working directory and above, "the `.claude` settings files, the `.claude/skills`, `.claude/agents`, `.claude/commands`, and `.claude/hooks` directories"; in `~/.claude`, "most of its contents". "If you add an `allowWrite` entry or an `Edit` allow rule that covers one of these paths, the protection still applies."
- Claude Code `plugins-reference.md`, "How Claude Code computes the version" (read, fetched): "The `version` field in the plugin's manifest comes first." Marketplace reference: `ref` "Defaults to the repository's default branch"; `github`, `url` and `git-subdir` plugin sources take `ref` and `sha`. Marketplace plugins are copied into `cache/<marketplace>/<plugin>/<version>/`.
- Claude Code `best-practices.md`, "Run sessions in parallel" (read, fetched): "give each its own checkout so the edits can't collide."
- Codex hooks page (read, fetched; the tool returned a summary of the truncated part): "The `matcher` field is a regex string"; MCP tools are matched by name "such as `mcp__filesystem__read_file`"; "`SessionEnd` and `Interrupt` use `1` second by default and support up to `3` seconds." Confirm the timeout sentence verbatim before relying on it.
- Codex plugins guide, `developers.openai.com/plugins/build/plugins` (read, fetched): "Git-backed entries may use `ref` or `sha` selectors"; plugins are copied to `~/.codex/plugins/cache/$MARKETPLACE_NAME/$PLUGIN_NAME/$VERSION/`; hook commands receive `PLUGIN_ROOT` and `PLUGIN_DATA`.
- Antigravity hooks page (read, fetched): "`call_mcp_tool|mcp_.*`: Match both default lazy-loaded MCP tool calls (`call_mcp_tool`) and eager MCP tools (`mcp_<server>_<tool>`)". Built-in tools include `write_file`, `edit_file`, `run_command`, `manage_task`, `invoke_subagent`, `generate_image`.
- GitHub Actions hardening guide (read, fetched): for inline scripts, "set the value of the expression to an intermediate environment variable."
- Cargo build-script reference (read, fetched): `cargo::error=MESSAGE`, "MSRV: Respected as of 1.84"; "Scripts should exit with a non-zero exit code to halt the build if there is an error." Cargo "Multiple locations": "when published to a registry like crates.io, it will use the registry version."
- Criterion book (read, fetched): "benchmarks should be run on a quiet computer"; the noise threshold "defaults to `+-2%`"; the FAQ advises against relying on benchmark results from CI.
- LSP 3.17 (read, fetched): `PublishDiagnosticsParams.version` is "the version number of the document the diagnostics are published for"; "The `initialize` request may only be sent once."
- Node.js `packages` (read, fetched): "When the `"exports"` field is defined, all subpaths of the package are encapsulated and no longer available to importers."

## P1: the verifier-findings plan

- `claude plugin validate --strict --profile directory .` (T2's `Check:`) fails: "--profile directory needs a plugin folder … ✘ Validation failed" (read).
- `docs/_generated/oracle-measurements.json`: `codemap_version` `"codemap 0.3.1"`, `generated_at` `2026-12-09T20:40:27.603Z`, `transitive_dependents.codemap.recall` `1`, `covering_tests.codemap.recall` `1` (read). The proof is from an older binary, and R2 found that Flow files with only recoverable errors are stored as parsed (read, below).
- `verifier-findings/START-HERE.md:37` says no row authorizes a paid benchmark run, while its row of the "Claude, Codex, Hermes now (Recommended)" answer names one (read).
- T15's status names open decisions (an oracle, race-video steps) that T16 and T17 record as completed (read). Their completion is itself a claim for P1 to check.

## K1: Hermes

- Hermes Agent at `~/.hermes/hermes-agent`, commit `4d04303818` (read).
- `tools/plugin_guard.py`: `EXCLUDED_DIRS` holds only `.git`, `__pycache__`, `node_modules`, `.venv`, `venv` and tool caches, and `_walk` scans every other file; there is no ignore file (read). `destructive_home_rm` is a `critical` pattern for `rm` with `-r` and a `$HOME` or `~` operand (`tools/skills_guard.py`) (read). A `dangerous` verdict returns `False` from `should_allow_plugin_install`, and "--force does not override a dangerous verdict" (read).
- `hermes_cli/plugins_cmd.py`, `_resolve_git_url`, accepts `owner/repo/path`, `owner/repo#path` and `<url>#path` (read). `plugins_cmd_install.py` resolves `tmp_target` to that subdirectory and calls `_scan_merged_tree(tmp_target, …)` (read). `website/docs/user-guide/features/plugins.md`: "A subdirectory install (owner/repo/path/to/plugin) downloads only that folder's files." (read).
- The flagged text is the upstream MCP registry schema's `description` at `schemas/manifests/mcp-registry-server.schema.json:16`, copied into `docs/_generated/types/mcp-registry-server.schema.ts:16`; `scripts/validators.mts` imports both (read). `schemas/package.json` `generate:manifests` downloads the schema with `curl` (read).
- The installation is documented as `hermes plugins install jmclaughlin724/ast-codemap` in `README.md`, `docs/integrations.mdx` and `docs/quickstart.mdx`; the benchmark installs `file://${REPO_ROOT}` (read).
- Probe for the acceptance, run from the repository root: `D=$(mktemp -d); git archive HEAD hermes/ast-codemap | tar -x -C $D; $HOME/.hermes/tools/python-3.14.7+20260901-darwin-arm64/bin/python3 -I -B -c "import sys; sys.path.insert(0, '$HOME/.hermes/hermes-agent'); from pathlib import Path; from tools.plugin_guard import scan_plugin, should_allow_plugin_install; r = scan_plugin(Path('$D/hermes/ast-codemap'), source='community'); print(r.verdict); print(should_allow_plugin_install(r)); [print(f.severity, f.file, f.pattern_id) for f in r.findings]"`. The interpreter exists at that path (read, `ls`, 2026-12-10).

## K2: installs and launchers

- `.claude-plugin/marketplace.json` names the plugin source `"./claude/ast-codemap"`; `.agents/plugins/marketplace.json` names `{"source":"local","path":"./codex/ast-codemap"}` (read). Both serve the plugin from the marketplace's checked-out branch.
- `scripts/codemap` reads the version from `Cargo.toml`, then the folder manifest; downloads `releases/download/v${PKG_VER}`; sends download errors to `2>/dev/null`; accepts a `codemap` on `PATH` only at the same version; and ends with `cargo build --release --quiet --manifest-path "$ROOT/Cargo.toml"` (read). No plugin folder holds a `Cargo.toml` (read). The three plugin-folder copies equal `scripts/codemap` byte for byte (read, `cmp`).
- `scripts/codemap.ps1` has the same unguarded fallback, a `catch { return $false }` around the download, and a weaker writability check (checker).
- `is_fresh` checks `Cargo.toml`, `Cargo.lock`, `build.rs` and `src/`, while `build.rs` reads `schemas/` (checker).
- The repository URL is typed in both launchers and both install scripts (checker).
- No manifest runs `antigravity/ast-codemap/scripts/codemap.ps1`; only the Codex manifest's `commandWindows` runs a `.ps1` (checker).

## R1: SQL

- `parse_each` holds `assert!(previous_start < Some(start), …)` (read). It returns `None` through `tokenize_with_location().ok()?` when the tokenizer rejects the file (read). `extract` returns `Extracted::unparsed("syntax error")` and drops the collected errors when no statement parsed (read).
- `delimiter_end` concatenates whole tokens until their text reaches the delimiter's length (read). `sqlparser` 0.64.0 `MySqlDialect::is_identifier_start` accepts `$`, so `END$$` is one word token (read, `dialect/mysql.rs`).
- `client_command` recognizes psql backslash commands only at a statement's first token (read).
- `sqlparser` 0.64.0 `parse_create_virtual_table` parses module arguments as a column list; its comment says the general argument syntax is something "we don't implement" (read). crates.io: `0.64.0` published `2026-11-09`; apache/datafusion-sqlparser-rs#3021, "SQLite: Support general module arguments in `CREATE VIRTUAL TABLE`", merged `2026-11-20` (read).
- `./scripts/codemap diagnostics --json` reports one rejected statement: `src/schema.sql` line `45`, "sql parser error: Expected: ), found: = at Line: 46, Column: 19" (read).
- A test in `src/lang/sql.rs` tolerates a rejected `CREATE VIRTUAL TABLE` in the project's own schema, citing `sqlparser` 0.64 (read). `keeps_the_statements_around_one_the_parser_rejects` and `diagnostics_report_a_rejected_sql_statement_and_index_the_rest` use FTS5 statements too (checker).

## R2: JavaScript and TypeScript

- `Lang::from_path` lower-cases the extension (read); `oxc_span` 0.162.0 `SourceType::from_path` matches lower-case extensions only (checker); `extract` in `src/lang/js.rs` returns that error with `?` (read); the extraction loop in `inventory::sync` collects into `Result` with `?`, so one file fails the whole sync (read).
- `extract` reports `flow` only inside `if ret.fatal_error` (read). `oxc_parser` 0.162.0 sets `is_flow_language` when any lexer or parser error exists and the first comment holds `@flow`, and `flow_error` clears the other errors (read, `src/lib.rs`). `extract` never reads `ret.errors` (checker). No test covers the `flow` reason (checker).
- The workspace fallback resolves `./{subpath}` relative to the package directory, which ignores `exports` (checker).
- A failed tsconfig load makes alias imports external with no note (checker).
- `exclude_authors` builds case-sensitive globs matched against `Name <email>`; `docs/configuration.mdx` says "case-insensitive exact match" (checker).
- **Did not hold:** "the Jest default globs are uncited" — `src/lang/js.rs` cites `jest-config` 30.4.2 above the list (read).

## R3: index consistency

- `extractor_identity` reads the metadata of `std::env::current_exe()` (read). `meta.extractor` is read before the sync and written in a later transaction; `sync_file` neither reads nor writes it (checker).
- `Store::write` begins `IMMEDIATE` with a busy timeout; the link passes read through `store.conn()` before they call `store.write` (checker).
- `WalkBuilder::new(&repo.root).overrides(…).build()` leaves hidden-file filtering on (read); `ignore` 0.4.35 enables it by default, and `.git` is skipped only through that rule, so turning it off must exclude `.git` (checker).
- An invalid workspace `package.json` is skipped with `continue`; a pre-epoch mtime becomes `0`; `python_note` is read and deleted but never set (checker).
- The index lock is one `Mutex` per process (`sync: Mutex<()>`) (read).

## R4: Rust, Python and Go

- All checker. Go tests are detected by function names, not `_test.go`. `//go:embed` drops `.`- and `_`-prefixed glob matches and does not walk directories, and a test pins this. `go.mod` read and parse errors are skipped. tree-sitter errors are ignored when symbols were extracted. `#[path]` is not captured. The macro list misses `include!` and the sqlx `_unchecked` forms. `cfg(all(test, …))` is missed. `is_shallow` and `merge_base` errors default silently. The coupling degree truncates, as its comment says code-maat does, while the doc says it rounds. `project.rs` drops `bin` and `package.json` errors; `[tool.poetry]` and the tool-specific PDM and Hatch tables are not read. `resolve_lib` is called twice and unwrapped.

## R5: hooks

- Codex post-edit calls `edited_file`, which knows only `NotebookEdit`, `Edit` and `Write`, so `apply_patch` falls through to `sync_after_unnamed_write` (read). Codex session-start discards the history result with `let _ =` (read).
- `codex/ast-codemap/hooks/hooks.json` sets `"timeout": 15` on `SessionEnd` (read).
- Codex matchers: `^apply_patch$` and `^Bash$`; Antigravity: `edit_file`, `write_file`, `run_command`; Claude Code post-edit also matches `^mcp__(?!plugin_ast-codemap_ast-codemap__).*$` (checker).
- `tests/cli.rs` asserts "apply_patch post-edit must refresh index silently" (checker). Post-edit ignores `tool_target_is_remote`; `FileChanged` is an empty arm; `patched_files` trims lines; the config watch uses the session `cwd` and compares suffixes (checker).
- `antigravity/ast-codemap/mcp_config.json` is written by hand, and nothing compares it with `mcp.json` (checker).

## R6: queries

- `symbols` maps its prefix with `path_prefix.and_then(|p| normalize_path(ctx.repo, p))`, which drops an unresolvable prefix (read); `ownership`, `diagnostics` and `map --focus` do the same, while `file_context` and `impact` return an error (checker).
- `impact` uses `base` only when `paths` is empty but reports it always (checker). The MCP `kind` description omits `union`, `namespace` and `constant` and lists kinds never emitted (checker). `src/mcp.rs` reads `CODEX_PROJECT_DIR` (checker).

## R7: LSP

- All checker. The second-`initialize` lockout happens only with concurrent requests. Problems are read from the index after the sync, and the file text later. `publish_diagnostics` sends no version. `.expect(` remains in `src/lsp.rs`.

## R8: lints

- `Cargo.toml` `[lints.clippy]` sets `allow_attributes`, `as_conversions` and four `cast_*` lints only (checker). Outside tests, `src/` holds one `assert!` (`src/lang/sql.rs`), one `.expect(` (`src/lsp.rs`) and one `.unwrap()` (`src/resolve/rust.rs`); `build.rs` has `.expect(` and `panic!` calls; `benches/codemap.rs` has `.unwrap()` calls (checker).

## R9: tests

- All checker. The language-name check uses `raw.contains(name)`. The benchmark checks skip through `quota_limited` and optional fields, over hand-copied structs. The concurrent session-start test asserts only exit codes. Two `git status` calls lack `Fixture::isolate`. `docs_reference_is_current` ignores stale extra files. The copy list is repeated in the test.

## N1: release script and tooling

- `scripts/release.mts` fails self-diagnostics only on `import_cycles`, `boundary_violations`, `unresolved_imports`, `unparsed_files` and `codeowners_errors`, then prints "✓ ./scripts/codemap diagnostics --json -> 0 findings" (read). The diagnostics output has the keys `boundary_violations`, `codeowners_errors`, `import_cycles`, `index_notes`, `path_prefix`, `rejected_statements`, `truncated`, `unparsed_files`, `unresolved_imports` (read).
- The manifests stamp only `benchmarks_sha256`, while both generators also read the widgets and oracle files (checker). The copy list omits `claude/ast-codemap/.claude-plugin/icon.png`, which exists and equals `assets/icon.png` (checker). Cancel calls ignore their status; runs are filtered by workflow name; the repository identity is typed in several files; `oxc/no-barrel-file` has no options (default threshold `100`); `generate-types.mts` skips a missing glob; `isStrictSemver` accepts leading zeros; `listReleases` reads one page; the Claude manifest is edited as text; SchemaStore URLs are unpinned (checker).

## Diagnostics gate

- `.github/workflows/ci.yml` repeats the five-list `jq` check in the Unix and Windows jobs and discards its output with `> /dev/null` (read for Unix, checker for Windows).
- `~/.gemini/config/AGENTS.md` Constraint 4 counts "narrowed verification subsets to force exit `0`" as escape hatches, and edge case 3 says "Never add escape hatches, silently drop strict flags, or filter commands to a passing subset" (read).
- Decision: the gate fails on every array the schema declares. Edited 2026-12-10: its one finding, `sqlparser` 0.64 rejecting the `symbols_fts` statement in `src/schema.sql`, is removed at its root by S1, which stops parsing SQL.

## N2: workflows

- `release.yml` passes `inputs.tag` through `env:` into a step that writes it to the `release_tag` output, and a later step expands `tag="${{ steps.resolve.outputs.release_tag }}"` inside `run:` (read).
- All checker: CI runs no plugin validator and no `release:verify`; the release workflow runs no test before `cargo publish`, defaults `publish_crate` to true and lets Trusted Publishing fail into a token fallback; `docs.yml` defers on every non-200 answer and installs Rust it does not need; `rust-version` `1.98` is never tested.
- **Did not hold:** "workflow actions are unpinned" — every `uses:` is pinned to a 40-character SHA (checker).

## N3: benchmark scripts

- `@anthropic-ai/claude-agent-sdk` 0.3.337 `sdk.d.ts` documents `usage` as "MAIN AGENT LOOP ONLY — excludes Task subagent, sidechain, and auxiliary model calls … Prefer modelUsage for token/cost accounting." (read).
- All checker: the runner reads `result.usage` and takes `modelIds[0]`; Hermes and Antigravity token fields are partly dropped; "turns" differs per agent; tests are graded by basename and hubs by substring; failed runs are graded; the receipt's "TRACKED" is a history-hotspot count; no binary or corpus `HEAD` is recorded; `--merge` drops `note` and `quota_limited`; the argument parser ignores unknown and empty flags.

## N4: components

- All checker: co-change recall is the planted fixture's (`coupling.recall_pct` `100.0`), and the oracle has no co-change field; agent recall is shown without `graded_against`, and no stored run has that field; "Apple M4 Max (14 cores), 36 GB RAM" is in no data file; measured zeros draw a minimum-width bar; the first-edit latency is the `hooks/pre_edit_repeat` bench, which times an early-return path; `Footer.astro` ignores the `footer` config.
- Decision on co-change: keep the figure, labelled "planted fixture pairs", outside the oracle-recall tables, because an accuracy figure names its ground truth and this one is a real measurement on a known-answer fixture.

## N5: generators

- All checker: the pre-edit and post-edit latencies are paired with work their benches do not time; a boundary violation and "(Auto-Fixed)" are typed by hand; the race end card shows the oracle's counts, while the replayed run records `148=yes, direct=4/4, tests=8/8`; video `duration_s` values are literals that differ from the frame sums in five videos; icons, bars, URLs and install commands are duplicated; the example's `git grep -l schema_ -- src/*.ts` cannot match its fixture.

## N6: docs

- All checker. Sentences are wrong about post-edit cycle and syntax checks, the context limit (`CONTEXT_LIMIT` is `10_000`, the docs say 2,000), the Antigravity adapter, the number of transactions, the lock scope, git at run time, the matchers and paths left over from before the plugin-folder move, `go.work` resolution, and the hand-typed tool and dialect counts. The v0.4.0 changelog is untagged, so it is corrected, not preserved.

## N7: docs build

- `node_modules/blume/dist/cli/chunk-8qc6p7b7.js` resolves `oxc-transform-react` from `@vitejs/plugin-react` and otherwise prints "React Compiler is enabled but `oxc-transform-react` could not be resolved; falling back to an uncompiled build. Reinstall Blume, or set `react: { compiler: false }` to silence this." (read). `oxc-transform-react` exists under `node_modules/blume/node_modules/`, not at the root (read).
- The intermittent `ERR_MODULE_NOT_FOUND` for `dist/.prerender/chunks/*.mjs` comes from one earlier session's run and was not reproduced on 2026-12-10. Edited 2026-12-10: reproduced 3 of 3 times by starting a second `npm run build` 2 s after a first in the same checkout; ten single builds passed. Astro 7.4.14 `core/build/static-build.js` empties the output directory at the start of a build and removes the prerender directory after generation (read).

## I1: project hooks

- `~/.claude/settings.json` denies `Edit(//**/.claude/settings.json)` (read). `~/.claude/hooks/AGENTS.md` lists "every `.claude` settings file" among the files only the user changes, and says "Change these files outside Claude Code" (read).
- `~/.claude/rules/claude-code-hooks.md` puts registrations in the project's `.claude/settings.json`, one folder and runner per event, generated registrations, exec form and dispatch proof (read). `~/.claude/rules/code-changes.md`: "Agent hooks are project-scoped feedback that run the repository's own tools" (read).
- With the sandbox on (`~/.claude` plan, U0), Bash cannot write `.claude/hooks/` (sandboxing "Protected paths", above), so a generator that writes there runs outside the sandbox or through the edit tools.
- The repository has no `CLAUDE.md`, so Claude Code reads `AGENTS.md` (read; `agent-instructions.md`).

## S1: SQL parsing

- What the SQL parser served: symbols and skeletons of `.sql` files, `sql` edges between `.sql` files (`link_sql`), and the `[sql].dialect` setting (read, `src/lang/sql.rs` 1,415 lines and `src/resolve/sql.rs` 192 lines before deletion). This repository's only `.sql` file is `src/schema.sql`, the index's own schema (`git ls-files '*.sql' '*.ddl' '*.pgsql'`).
- What did not need it: co-change comes from git history for every tracked file; `include_str!`, `sqlx::query_file*!` and `//go:embed` resolve against `SELECT path FROM files`, which holds every tracked file (`link_rust`, `link_go` in `src/inventory.rs`); `CODEOWNERS` and ownership cover every tracked file (read).
- Why it was removed: `sqlparser` 0.64.0 rejects valid SQLite (`parse_create_virtual_table`: "but we don't implement that"); the fix, apache/datafusion-sqlparser-rs#3021, merged on 2026-11-20 and is in no release (newest tag `v0.64.0`, 2026-11-04; `gh release list`, `gh pr view 3021`, 2026-12-10); a release needs a release candidate and at least three PMC votes (`dev/release/README.md`), and the last four releases came 57 to 129 days apart (tag dates). Where a statement ends is decided by each client, and the extractor kept hand copies of those rules, which Constraint 10 forbids. `tree-sitter-sequel` 0.3.13, the other upstream SQL grammar, ships `highlights.scm` and `indents.scm` and no `tags.scm` (GitHub `DerekStride/tree-sitter-sql` `queries/`, 2026-12-10), so a definition query would be written by hand (Constraint 12).
- User, 2026-12-10: "this clearly is not going to be an option to use sqlparser. you need to audit the root purpose for this even being necessary. what's the point of this and how is it used?", then "Remove SQL parsing (Recommended)".
- `diagnostics.rejected_statements` was added in `c3b3493`, which no tag contains (`git tag --contains`), so S1 renamed it to `parse_errors` without a compatibility path.

## M1: measurements

- The stored Criterion timings come from runs under load. The figures are claims in `verifier-findings/CONTEXT.md` (load about 47, then 6.48 to 28.54), and the Criterion book asks for a quiet computer (read, fetched).

## M2: push

- The plan pushes once, after M1, as `verification.md` says. Every failure is fixed. Edited 2026-12-10: the self-diagnostics steps no longer have an expected failure, because S1 stopped parsing SQL.

## M3: release

- User, 2026-12-10: "Cut v0.4.0 last (Recommended)". Edited 2026-12-10: the release no longer waits for `sqlparser`, because S1 removed it.

## M4: quotas

- Quota dates are above (`agy usage`). The Codex usage limit "until 2027-01-05" comes from an earlier session and is not verified; check it when M4 runs.

## Rejected approaches

- **Untrack or reword the MCP registry schema for Hermes.** Hermes's documented subdirectory install scans only the plugin folder, so the schema stays an unedited upstream copy.
- **Narrow the diagnostics gate, or exempt the FTS5 statement.** Constraint 4 and edge case 3 forbid it.
- **Depend on `sqlparser` from git until a release.** crates.io would publish with the registry version, so the shipped crate and CI would differ (Cargo "Multiple locations": "when published to a registry like crates.io, it will use the registry version").
- **Wait for `sqlparser` 0.65.** No release candidate exists, and the parser's other gaps (client statement rules) would remain.
- **Override `Dialect::parse_statement` for `CREATE VIRTUAL TABLE`.** It is a hand-written parser for the missing capability, which Constraint 12 forbids.
- **Gate only the four defect lists that the `diagnostics` command describes.** That narrows the gate to pass, which Constraint 4 forbids, while the cause stays.
- **A separate checkout per parallel session.** Upstream advises it; the user's "NO WORKTREES" rule overrides it.
