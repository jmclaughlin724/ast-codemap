# Tasks

Authority and order are in [START-HERE.md](START-HERE.md). The evidence for each finding, and its verdict, is in [CONTEXT.md](CONTEXT.md) under the section that this task names. Code is cited by symbol, because line numbers move as tasks land. Each task first reads the upstream owner in its `Owners` item, confirms each finding against the code, drops a finding that does not reproduce (with the reason in its commit message), and commits on `master` with `git commit --only` once its `Check:` passes. The full gate runs once, in M1.

## P1. Reconcile the verifier-findings plan with the evidence

- Owner paths: `.claude/plans/verifier-findings/START-HERE.md`, `TASKS.md`, `CONTEXT.md`.
- Owners: the planner skill (`~/.claude/skills/planner/SKILL.md`, "Execute and resume", step 1; `references/structure.md`); each task's own `Check:` command.
- Findings: CONTEXT.md, "P1: the verifier-findings plan".
- Required change:
  - Treat every recorded status as a claim. Rerun each `Check:` line that needs no paid run and no exhausted quota, and set each status from that result.
  - T2: replace its `Check:` line, which now fails ("--profile directory needs a plugin folder"), with one that names a plugin folder.
  - T19: keep it `in_progress`. Its oracle proof was measured by `codemap 0.3.1`, and R2 finds Flow files that are stored as parsed; it closes after R2 and M1.
  - T15: remove the open decisions that later tasks settled, and point its blockers at M4 of this plan.
  - T12: name the dated quota and limit blockers, each with its source.
  - `START-HERE.md`: correct the sentence that says no row authorizes a paid benchmark run while a row does, and point to this plan for the authority this plan holds.
  - Fix every owner path that the plugin-folder move left stale (`hooks/hooks.json`, `hooks/codex-hooks.json`).
- Preserved behavior: the quoted words in the authority table; the task IDs.
- Acceptance:
  - Every status line cites a check run in this session, or a blocker with its source and date.
  - Every owner path in `verifier-findings/TASKS.md` exists (`ls`).
- Check: `node /Users/johnmclaughlin/.claude/skills/planner/scripts/check-plan.mts .claude/plans/verifier-findings`
- Predecessors: none.
- Status (2026-12-10): completed; the plan check exits 0. Rerun on 2026-12-10: `npm run release:verify` (exit 0), `claude plugin validate --strict --profile directory claude/ast-codemap`, `npm run bench:agents -- --payloads-only`, `npm run marketing:receipt -- --all-presets`, `npm run og`, `npm run marketing:assets`, `npm run bench:oracle`, `npm --prefix schemas run generate` and `npm run release:prepare -- 0.4.0`, all exit 0. T1, T2, T3, T5, T6, T8, T9, T10, T11, T13 and T14 are `completed`; T4, T16, T17, T18 and T19 reopened with the task here that owns each gap; T7, T12 and T15 wait on M4.

## K1. Hermes installs from its own plugin folder

- Owner paths: a new `hermes/ast-codemap/` (manifest, `mcp.json`, launcher, skill), the copy list in `scripts/release.mts` (`cmdPrepare`), the manifest test `plugin_manifests_and_versions_are_consistent` in `tests/cli.rs`, `AGENTS.md` (the "Each agent installs its own plugin folder" line), the Hermes install lines in `README.md`, `docs/integrations.mdx` and `docs/quickstart.mdx`, the Hermes bullet in the missing-capabilities section of `docs/integrations.mdx`, and the Hermes install call in `scripts/bench-headless-agents.mts`.
- Owners: Hermes's subdirectory install (`~/.hermes/hermes-agent/hermes_cli/plugins_cmd.py`, `_resolve_git_url`; `plugins_cmd_install.py`, which scans `tmp_target`; `website/docs/user-guide/features/plugins.md`); `scan_plugin` and `should_allow_plugin_install` in `tools/plugin_guard.py`; `release:prepare`, which already fills the other plugin folders from the root originals.
- Findings: CONTEXT.md, "K1: Hermes".
- Required change:
  - Create `hermes/ast-codemap/` and let `release:prepare` fill it from the root originals, as it fills the Codex and Antigravity folders.
  - Document `hermes plugins install jmclaughlin724/ast-codemap/hermes/ast-codemap` (or the `#hermes/ast-codemap` form Hermes documents) everywhere the root install is documented now.
  - The benchmark installs `file://<repo>#hermes/ast-codemap`.
  - Correct the `AGENTS.md` line that says Hermes installs the repository root "because Hermes installs only from a Git URL".
  - Move the Hermes bullet out of "Verified missing native upstream capabilities", because Hermes has the capability and the cause was this repository's layout.
  - The vendored MCP registry schema and its generated type stay tracked and unedited.
- Preserved behavior: `server.json` is still validated against the upstream MCP registry schema; the other three plugin folders are unchanged.
- Acceptance:
  - `scan_plugin` on a `git archive` export of `hermes/ast-codemap` at the new `HEAD` returns a verdict that is not `dangerous`, and every remaining finding is listed in the commit message. Command in CONTEXT.md, "K1: Hermes".
  - `hermes plugins validate --json` on that export exits zero.
  - `cargo test --test cli plugin_manifests_and_versions_are_consistent` covers the Hermes folder and passes.
- Check: `cargo test --test cli plugin_manifests_and_versions_are_consistent && npm run release:verify -- --allow-dirty`
- Predecessors: none.
- Status (2026-12-10): completed; `cda81a3`. The `Check:` exits 0 (after an `oxfmt` fix to the bench script). `scan_plugin` on a `git archive` of `hermes/ast-codemap` at `cda81a3`: verdict `safe`, no findings, `(True, 'Allowed (clean scan)')`. `hermes plugins validate --json`: `"ok": true`.

## K2. Every documented install runs a released binary

- Owner paths: `scripts/codemap`, `scripts/codemap.ps1`, `scripts/install.sh`, `scripts/install.ps1`, `.claude-plugin/marketplace.json`, `.agents/plugins/marketplace.json`, `cmdCut` in `scripts/release.mts`, the plugin-folder copies (through `release:prepare`), `antigravity/ast-codemap/scripts/codemap.ps1`, `tests/cli.rs`, and the install sections of `README.md` and `docs/integrations.mdx`.
- Owners: Claude Code `plugins-reference.md` ("How Claude Code computes the version") and `plugins/marketplace-reference.md` (plugin sources `git-subdir` with `ref` and `sha`); the Codex plugins guide (`developers.openai.com/plugins/build/plugins`: "Git-backed entries may use `ref` or `sha` selectors"); Hermes `--ref`; `no-silent-failures.md`.
- Findings: CONTEXT.md, "K2: installs and launchers".
- Required change:
  - Pin each marketplace entry to the commit of the latest release with a `git-subdir` source and its `sha`. `release:cut` writes the new pin after it tags, so a marketplace install never serves an unreleased version from `master`. Choose the pin that works before v0.4.0 exists from the sources above, and record the choice with its source in this row.
  - Document a released `--ref` for Hermes and a released tag for the Antigravity clone-and-install path.
  - Launchers: run the source build only where a `Cargo.toml` exists; print download errors instead of discarding them; make the bash and PowerShell resolution order and checks identical; add `schemas/` to the freshness check; read the repository URL from the manifest; correct the `cargo install` advice so it names a version that exists.
  - Remove `antigravity/ast-codemap/scripts/codemap.ps1`, which no manifest runs, with its copy-list and test entries (Constraint 5).
  - Add a CI step, and a test where the platform allows it, that runs each plugin folder's launcher with no `codemap` on `PATH`.
- Preserved behavior: a checkout with `cargo` still builds from source; checksum verification of downloads.
- Acceptance:
  - In a scratch `HOME` with no `codemap` on `PATH`, each plugin folder's launcher prints a released version, or fails only with a message that names a working remedy. Probe in CONTEXT.md, "K2: installs and launchers".
  - The new probe fails at `1a9f62a` and passes after the fix.
  - `claude plugin validate claude/ast-codemap` and `agy plugin validate antigravity/ast-codemap --strict` exit zero.
- Check: `cargo test --test cli plugin_manifests_and_versions_are_consistent && claude plugin validate claude/ast-codemap && agy plugin validate antigravity/ast-codemap --strict`
- Predecessors: K1, because both edit the copy list and the install docs.
- Status (2026-12-10): completed; the `Check:` exits 0, and so do `claude plugin validate --strict .claude-plugin/marketplace.json`, `check:plugin-copies`, typecheck, lint and format. Pin choice: both marketplaces pin the v0.3.1 commit `f2fe1f0a` with the `url` source (`url`, `ref`, `sha`), which Claude Code's schema and Codex's `RawMarketplaceManifestPluginSourceObject` (`codex-rs/core-plugins/src/marketplace.rs` at `rust-v0.175.0`) both accept; v0.3.1 keeps the plugin at the repository root, so a `git-subdir` pin starts with the first release that has the folders. `scripts/release.mts` owns both files: `pinnedMarketplaces` takes the commit and the layout from git, `release:cut` writes and pushes the pin after it verifies the release assets, `release:pin-marketplaces` writes it for HEAD's newest tag, and `check:marketplace-pins` (also in `release:verify`) failed on a drifted `ref` and passes on the pin. A live install was not run: the `shell-paths` hook refuses a `claude` started with another config directory, and an install into the real configuration is outside this task. The launchers resolve in one order (a source checkout is a `Cargo.toml` plus `cargo`), print every download failure, watch `schemas/package.json` and the top-level `schemas/*.schema.json` that `build.rs` reads, and read the repository URL from the manifest; the install scripts keep theirs, because they run piped from `curl` with no manifest beside them. `antigravity/ast-codemap/scripts/codemap.ps1`, which no manifest ran, is removed with its copy-list entry. `plugin_folder_launchers_run_a_release_binary_or_name_the_release` runs all four plugin launchers with `cargo` and no `codemap` on `PATH` (exit 1, release URL named) and installs a checksummed release from a file URL; with the `1a9f62a` launcher it failed with exit 101, "manifest path … Cargo.toml does not exist". The Antigravity and Hermes docs and README prompts clone or `--ref` the release tag (`git ls-remote` lookups print `v0.3.1` and `f2fe1f0a`). The PowerShell launcher parses (`pwsh` `Parser.ParseFile`, 0 errors); only N2's Windows CI step runs it.

## R1. The SQL extractor reports what it cannot read

- Owner paths: `src/lang/sql.rs` and its `mod tests`; the FTS5 bullet in `docs/integrations.mdx`.
- Owners: the mysql client manual (`mysql-commands.html`, delimiter recognition); the psql manual (meta-commands, `\g` family); sqlite `complete.c` (`sqlite3_complete`); `sqlparser` 0.64.0 (`Tokenizer`, `Parser::parse_create_virtual_table`, `dialect/mysql.rs` identifier rules).
- Findings: CONTEXT.md, "R1: SQL".
- Required change:
  - Replace the `assert!` in `parse_each` with a stop that reports the file as unparsed, with a reason that names the cause, through `Extracted::unparsed`.
  - Recognize a client delimiter from the source text at a token's span, so `END$$` ends a statement under `DELIMITER $$`.
  - Recognize psql commands that run the buffer at the end of a line (`\g`, `\gset`, `\gx`, `\gexec`, `\watch`).
  - When the tokenizer rejects the file, report the reason and line instead of a bare `None`.
  - Keep the collected parse errors when no statement parsed.
  - For each hand-copied client rule (`MYSQL_COMMANDS`, the `complete.c` transition table, the psqlscan rules), search crates.io for an owner. Use one that exists; otherwise record the gap in `docs/integrations.mdx` under Constraint 12 with its source.
  - Record the FTS5 module-argument gap in `docs/integrations.mdx`, with the `parse_create_virtual_table` comment quoted and apache/datafusion-sqlparser-rs#3021 linked.
- Preserved behavior: statements around a rejected one are still indexed (`keeps_the_statements_around_one_the_parser_rejects`).
- Acceptance:
  - `parse_each` holds no `assert!`; a temporary edit that stops the loop from advancing makes `cargo test --lib lang::sql` report the file as unparsed, with no panic and no hang (record it in the commit message, then revert the edit).
  - A test indexes the table after `DELIMITER $$ … END$$ … DELIMITER ;`, and one indexes a table after a `\gset` line; both fail before the fix (`cargo test --lib lang::sql`).
- Check: `timeout 300 cargo test --lib lang::sql && cargo clippy --all-targets -- -D warnings`
- Predecessors: none.
- Status (2026-12-10): completed; `7d28883`. The `Check:` exits 0 (`13` tests). With the delimiter split disabled the `$$` test failed, with the psql terminator disabled the `\gset` test failed, and with a loop forced not to advance the run ended in 3 s with each file reported unparsed and no panic; all three edits were reverted. The client rules no crate owns, and the FTS5 gap, are recorded in `docs/integrations.mdx`.

## R2. JavaScript and TypeScript files are read and reported correctly

- Owner paths: `src/repo.rs` (`Lang::from_path`, history author matching), `src/lang/js.rs`, new tests in `tests/cli.rs`, `docs/configuration.mdx` and `docs/usage-guide.mdx` (the `exclude_authors` and `__tests__` lines).
- Owners: `oxc_span` 0.162.0 `SourceType::from_path`; `oxc_parser` 0.162.0 `ParserReturn` (`fatal_error`, `is_flow_language`, `errors`); `oxc_resolver` and the Node.js "Subpath exports" rules; `globset` for author patterns.
- Findings: CONTEXT.md, "R2: JavaScript and TypeScript".
- Required change:
  - One file with an extension oxc rejects (such as `.JS`) is reported as unparsed with its reason and no longer fails the whole sync.
  - Report a Flow file as `flow` whenever `is_flow_language` is true, and report recoverable parse errors, independent of `fatal_error`.
  - The workspace fallback resolves a subpath only when the target package declares no `exports`, or its `exports` lists the subpath.
  - A tsconfig that fails to load is reported as an index note.
  - Make `exclude_authors` and its two doc lines agree, choosing the behavior from the config schema's own doc comment.
  - Correct the `__tests__` wording in `docs/usage-guide.mdx`.
- Preserved behavior: the Jest default-glob list and its citation (the claim that it was uncited did not hold); the decision "Keep oxc only" (no second parser for Flow).
- Acceptance:
  - A fixture with `src/Legacy.JS` syncs, and `diagnostics` lists that file with a reason (`cargo test --test cli`).
  - Tests with a fatal Flow file and a Flow file with only recoverable errors both report the reason `flow`; each test fails with the `flow` branch removed (`cargo test --test cli`).
  - An import of a subpath that the target's `exports` omits stays unresolved (`cargo test --test cli`).
- Check: `cargo test && cargo clippy --all-targets -- -D warnings`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (`57` library and `52` CLI tests). Three new CLI tests each failed with their fix reverted: `src/Legacy.JS` stopped the sync ("extracting src/Legacy.JS: Unknown file extension"), the recovered Flow file was indexed as parsed, `@acme/ui/internal/secret` resolved past `exports`, and the missing `extends` gave no note. oxc_resolver 11.25.0 skips an unloadable `extends` and records it in `TsConfig::diagnostics`, so the `js_note` index note reads those diagnostics as well as load errors. `src/repo.rs` needed no change: `Lang::from_path` already classes `.JS` as JavaScript.

## R3. The index stays consistent with several writers and covers dotfiles

- Owner paths: `src/inventory.rs`, `src/graph.rs`, `src/store.rs`, new tests in `tests/cli.rs`.
- Owners: SQLite transaction isolation (`sqlite.org/lang_transaction.html`, `isolation.html`); `Store::write` (`BEGIN IMMEDIATE`); `ignore` 0.4.35 `WalkBuilder::hidden`; Rust `std::env::current_exe` platform notes.
- Findings: CONTEXT.md, "R3: index consistency".
- Required change:
  - Each link pass (`link_rust`, `link_python`, `link_go`, `link_sql`, `relink_js`, `assign_packages`, `mark_generated`) reads what it writes inside the same `Store::write` transaction; `graph.rs` reads its three tables inside one read transaction.
  - Read the stored extractor identity inside the write transaction that sets it, make `sync_file` check it, and derive the identity from the running code, not from the file at `current_exe()`.
  - Index dotfiles: `.hidden(false)` with `.git` excluded explicitly, so the index covers "every non-ignored file" as `docs/how-it-works.mdx`, the skill and the MCP instructions say.
  - Report an unreadable or invalid workspace `package.json` and an mtime before the epoch; remove the never-written `python_note` read.
- Preserved behavior: `concurrent_history_updates_count_each_commit_once` and `another_codemap_binary_extracts_every_file_again` pass; `.codemap/` stays out of the index.
- Acceptance:
  - Edited 2026-12-10: a row that one binary's process writes (its post-edit hook) is extracted again by the next sync of another binary, and the test fails before the fix (`cargo test --test cli another_codemap_binary_extracts_every_file_again`). Two processes run at once cannot be ordered without a pause inside one of them, so the test orders the two writers instead.
  - Edited 2026-12-10: a fixture's `.github/workflows/ci.yml` is in the index (`codemap context`), and the index tracks exactly the files `git ls-files --cached --others --exclude-standard` lists (`cargo test --test cli hidden_files_are_indexed_and_git_internals_are_not`). `map` lists only parsed source files (`RepoMap::files`), so a YAML file never appears there.
- Check: `cargo test --test cli && cargo clippy --all-targets -- -D warnings`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (`54` CLI tests, `57` library tests). Each `files` row now records the binary that extracted it (`files.extractor`, `SCHEMA_VERSION` 5), written in the statement that writes the row, so neither a hook's `sync_file` nor a concurrent sync can leave a row whose stated extractor is wrong; the identity is read once per process, first in `run`. The link passes read their rows in the transaction that replaces their edges; `relink_js` resolves before the lock and re-reads its imports inside it. `Graph::load` reads in one transaction. Hidden files are walked, `.git` is skipped by name, `.codemap/` stays out through its `.gitignore`. A pre-epoch modification time is stored as negative nanoseconds; an unreadable `package.json` is the `npm_note` index note; `python_note`, never written, is gone. Proofs: with `sync_file` keeping the old row's extractor the rebuilt binary extracted `(0, 8)` instead of `(1, 8)`; without the `.git` skip the index tracked `36` files against git's `4`; without `hidden(false)` `.github/workflows/ci.yml` was "not in the index"; without the note the broken `package.json` gave no note.

## R4. Rust, Python and Go extraction follows each toolchain's rules

- Owner paths: `src/lang/tags.rs`, `src/resolve/rust.rs`, `src/resolve/python.rs`, `src/resolve/go.rs`, `src/history.rs`, `src/project.rs`, and the doc lines each finding names.
- Owners: the `go` command docs on test files (`_test.go`); `pkg.go.dev/embed`; the installed `tree-sitter-rust`, `tree-sitter-python` and `tree-sitter-go` `tags.scm`; the Rust Reference on the `path` attribute; `gix` `is_shallow` and `merge_base`; `pyproject-toml` 0.13.7.
- Findings: CONTEXT.md, "R4: Rust, Python and Go".
- Required change: decide Go test files by the `_test.go` suffix; resolve `//go:embed` as pkg.go.dev/embed says and correct the test that pins the wrong behavior; report `go.mod` read and parse errors; record a parse-error row when tree-sitter reports errors and symbols were still extracted; support `#[path]` on `mod`; correct the Rust macro list; detect `cfg(all(test, …))`; report history errors instead of defaulting them; make the coupling doc say "truncated" (the code follows code-maat); report `project.rs` errors; bind `resolve_lib` once instead of the `.unwrap()`; correct the symbol-kind and Python-manifest doc lines.
- Preserved behavior: precision of existing Rust, Python and Go edges.
- Acceptance:
  - A Go fixture with `func TestConnection()` in a non-test file keeps its importer's edge and reports no unresolved import (`cargo test --test cli`).
  - Each other fixed finding has a test that fails without its fix (`cargo test`).
- Check: `cargo test && cargo clippy --all-targets -- -D warnings`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (`63` library and `57` CLI tests). Nine new tests each failed with their fix reverted: the `TestConnection` fixture reported `example.com/app/db` unresolved, `db/conn.go` was a test file, `all:image` lost its subtree, `#[path = "impls/unix.rs"] mod sys;` linked nothing, `include!` gave no item, the recovered Python error gave no row, `cfg(all(test, unix))` was not test code, the broken `go.mod` gave no note, and the name-less string `bin` gave no manifest error. `//go:embed` follows Go 1.26 (`src/embed/embed.go`, and `resolveEmbed` in `cmd/go/internal/load/pkg.go`, which walks a named directory from itself, so `image/*` embeds `image/_draft/a.png`); the old test pinned the wrong rule. sqlx macro names and argument positions come from sqlx 0.9.1 on docs.rs. Not covered by a failing test: the history change, which keeps the rebuild for a pruned stored head (`has_object`) and passes other `merge_base` and `is_shallow` errors up (no fixture produces a traversal error), and the `resolve_lib` rebind, which changes no behavior. `#[path]` on an inline module block is not followed; `docs/how-it-works.mdx` says so. Symbol-kind docs now match the installed `tags.scm` captures (no Rust `const`/`static`, no Go `const`/`var`/alias, Python `constant`); Python manifests are PEP 621 only.

## R5. Agent hooks report what their docs promise for every agent

- Owner paths: `src/hooks.rs`, `claude/ast-codemap/hooks/hooks.json`, `codex/ast-codemap/hooks/hooks.json`, `antigravity/ast-codemap/hooks.json`, `antigravity/ast-codemap/mcp_config.json`, hook tests in `tests/cli.rs`, the "Hooks" section of `AGENTS.md`, `docs/hooks.mdx`, `antigravity/ast-codemap/README.md`.
- Owners: the Codex hooks page (`learn.chatgpt.com/docs/hooks`: regex matchers, MCP tools named `mcp__<server>__<tool>`, `SessionEnd` timeout limit); the Antigravity hooks page (`antigravity.google/docs/hooks`: `call_mcp_tool` and `mcp_<server>_<tool>`); Claude Code `hooks.md` ("Matcher patterns", plugin MCP names); Codex `apply_patch.lark` at the pinned tag; the generated input types in `schemas/`.
- Findings: CONTEXT.md, "R5: hooks".
- Required change:
  - Codex post-edit takes the patched files from `patched_files`, re-indexes them and reports their problems; replace the test that asserts silence.
  - Report the Codex session-start history error; honour `tool_target_is_remote` in post-edit; give `FileChanged` the same visible handling as Antigravity's unsupported actions; parse patch markers only at the start of a line; watch the configuration file that `Config::find_path` returns and match it by file name.
  - Set the Codex `SessionEnd` timeout within the documented limit.
  - Add post-edit groups for MCP tool calls in Codex and Antigravity with the narrowest pattern each owner documents, and skip codemap's own MCP calls by reading the typed tool name.
  - Give `mcp_config.json` one owner: generate it from `mcp.json`, or document why Antigravity needs its own format.
  - Make the `AGENTS.md` "Hooks" section and `docs/hooks.mdx` match.
- Preserved behavior: Claude Code hook behavior; Antigravity's always-exit-zero contract.
- Acceptance:
  - A Codex `apply_patch` post-edit that adds a broken import reports that import (`cargo test --test cli hook`).
  - Each agent's MCP post-edit path has a test (`cargo test --test cli hook`).
- Check: `cargo test --test cli hook && claude plugin validate claude/ast-codemap && agy plugin validate antigravity/ast-codemap --strict`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (`61` CLI tests in the full run, both validators). Each new or changed test failed with its fix reverted: the Codex adapter test got no report for the broken import; `codex_hooks_refuse_file_changed_and_skip_remote_targets` saw `file-changed` succeed silently and, separately, a remote target indexed and reported; the malformed-config session start from `sub/` watched nothing; `hook_manifests_cover_mcp_tools_and_codex_limits` failed on a missing Codex `^mcp__.*$`, a `SessionEnd` timeout of `15`, and a missing Antigravity `call_mcp_tool`; the unit tests failed on an indented marker and on `docs/example.codemap.toml`. Codex source at `rust-v0.175.0` settles the open facts: `SESSION_END_MAX_TIMEOUT_SEC = 3` (`hooks/src/events/session_end.rs`), matchers compile with Rust's `regex` (`engine/matcher.rs`), and MCP hook names are `mcp__<namespace>__<tool>` with a namespace Codex may extend with a hash (`core/src/tools/handlers/mcp.rs`, `codex-mcp/src/tools.rs`), so codemap's own MCP calls are not excluded in Codex or Antigravity and the post-edit sync after them finds the index current. `mcp_config.json` is generated from `mcp.json` without `type`, which `agy plugin validate --strict` refuses. Not covered by a failing test: the Codex session-start history error, which no fixture can provoke.

## R6. Query commands refuse input they cannot apply

- Owner paths: `src/render.rs`, `src/mcp.rs`, `src/cli.rs`, the regenerated files under `docs/_generated/`.
- Owners: `normalize_path` and `rel_string` in `src/repo.rs`; the symbol kinds the extractors emit; the Codex plugin environment documentation (`PLUGIN_ROOT`, `PLUGIN_DATA`).
- Findings: CONTEXT.md, "R6: queries".
- Required change: an unresolvable path filter in `symbols`, `ownership`, `diagnostics` and `map --focus` is an error, while `.` and the repository root still mean the whole repository; `impact` reports `base` only when it used it; derive the `kind` description from the extractors' kind set and regenerate the schemas; keep `CODEX_PROJECT_DIR` only if Codex documents it; make the MCP instructions match R3's dotfile decision.
- Preserved behavior: valid filters return the same results.
- Acceptance: `codemap symbols foo --path-prefix ../x` exits nonzero with a message naming the prefix (`cargo test --test cli`).
- Check: `CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current && cargo test --test cli`
- Predecessors: R3, for the MCP instruction text.
- Status (2026-12-10): completed; the `Check:` exits 0 (`62` CLI tests). `queries_refuse_filters_they_cannot_apply` covers `symbols --path-prefix`, `owners`, `diagnostics` and `map --focus` with `../x`, `.` and the absolute root as the whole tree, `impact --base` beside paths, and an unknown `--kind`; it failed with `../x` widened to the whole tree ("exit status: 0") and again with `base` accepted beside paths. Edited required change: `impact` refuses `base` together with paths instead of reporting it, because the MCP description defines `base` only for empty `paths` ("plus `base` changes"). The kind set has one owner, `inventory::SymbolKind`, which every extractor now produces; the MCP `kind` schema is its generated `enum` and the CLI lists it as possible values (`docs/_generated/_cli.md`). `CODEX_PROJECT_DIR` is removed: `gh search code` finds it nowhere in `openai/codex`, and Codex starts a plugin's server in `PLUGIN_ROOT` (`codex-mcp` `agent_plugin_config.rs`). The MCP instructions' "every non-ignored file" holds after R3 indexed hidden files, so they are unchanged.

## R7. The language server keeps working under protocol edge cases

- Owner paths: `src/lsp.rs`, LSP tests in `tests/cli.rs`.
- Owners: LSP 3.17 (`publishDiagnostics` `version`; "The `initialize` request may only be sent once"); `tower-lsp-server` 0.24.0-rc.1 `service/layers.rs`.
- Findings: CONTEXT.md, "R7: LSP".
- Required change: remove the `.expect`; send the document version with published diagnostics; read the file text in the same step as the index problems it annotates; a second concurrent `initialize` is rejected without leaving the server unusable.
- Preserved behavior: the pull-diagnostics answer on failure (`RequestFailed`).
- Acceptance: a test sends two pipelined `initialize` requests and then a request that succeeds (`cargo test --test cli`).
- Check: `cargo test --test cli lsp && cargo clippy --all-targets -- -D warnings`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (`8` LSP tests). `lsp_server_stays_usable_after_two_pipelined_initialize_requests` failed with the old `set(...).map_err(invalid_request)` ("Server not initialized", `-32002`, on the next request), because `tower-lsp-server` `InitializeService::call` resets its state to uninitialized when a concurrent `initialize` fails; a concurrent second call now gets the first call's answer. `.expect` is gone: a handler without the client's support reports it. Edited required change: the server takes no `didChange` (it syncs open, close and save), so it knows no current document version and sends none; the ordering defect the version was meant to fix is closed by a per-document publish number, and only the last publish started for an open document sends. The text that places the diagnostics is read before the sync and used only when its content hash equals the indexed row's, with up to three reads. No deterministic test covers the publish order or the re-read; both need a write that lands between two steps of one request.

## R8. Lints reject assertions and panics outside tests

- Owner paths: `Cargo.toml` (`[lints.clippy]`), `build.rs`, `benches/codemap.rs`, and any file the lints flag.
- Owners: Clippy's `unwrap_used`, `expect_used` and `panic` lints; the Cargo build-script reference (`cargo::error=MESSAGE`, "MSRV: Respected as of 1.84"; "Scripts should exit with a non-zero exit code to halt the build if there is an error").
- Findings: CONTEXT.md, "R8: lints".
- Required change: enable the three lints without an `allow` knob; `build.rs` reports failures through `cargo::error` or a `Result` from `main`; benches return errors instead of unwrapping.
- Preserved behavior: tests return `Result` and fail with `bail!` (repository `AGENTS.md`).
- Acceptance: a temporary `.unwrap()` in `src/` fails `cargo clippy --all-targets -- -D warnings` (record it in the commit message, then revert it).
- Check: `cargo clippy --all-targets -- -D warnings && cargo test`
- Predecessors: R1, R4, R7, N5, which remove the current sites.
- Status (2026-12-10): completed; the `Check:` exits 0 (clippy on every target, then `cargo test` 64 unit and 63 CLI passed), and `cargo fmt --check` exits 0. `Cargo.toml` denies `unwrap_used`, `expect_used` and `panic`, plus `todo`, `unimplemented` and `unreachable` (each confirmed with `cargo clippy --explain` on clippy 0.1.100), with no `allow-*-in-tests` setting. `build.rs` returns a `Result` and prints each failure line as `cargo::error` (Cargo book, "Build Scripts": the error instruction displays the error "after the build script has finished running, and then fail[s] the build"; MSRV 1.84, crate MSRV 1.98). The bench's `main` makes the calls `criterion_main!` makes in criterion 0.8.2 `src/macros.rs` but returns a `Result`; `bench_steps` times a fallible step and returns its first error. Probes: a temporary `.unwrap()` in `src/repo.rs` failed clippy (exit 101, "used `unwrap()` on a `Result` value") and was reverted; a temporary invalid `schemas/zz-r8-probe.schema.json` failed `cargo check` (exit 101, "parsing schemas/zz-r8-probe.schema.json: key must be a string") and was removed; `cargo bench --bench codemap -- codeowners` ran through the new `main` (exit 0). No `assert!`, `unreachable!`, `todo!` or `unimplemented!` remains in `src`, `build.rs`, `benches`, `examples` or `tests`.

## R9. Tests fail when the behavior they name breaks

- Owner paths: `tests/cli.rs`.
- Owners: `Fixture::isolate` in `tests/cli.rs`; the generated benchmark report schema; the plugin copy-list owner that N1 establishes.
- Findings: CONTEXT.md, "R9: tests".
- Required change: match language names as whole words; stop the benchmark checks from skipping themselves through optional fields, and read the report through its generated schema; assert the concurrent session-start outcome, not only exit codes; isolate the `git status` calls; fail `docs_reference_is_current` on a stale extra file; derive the copy list from its owner.
- Preserved behavior: each test's stated intent.
- Acceptance: for each repaired test, a temporary removal of the behavior makes it fail; each such run is listed in the commit message (`cargo test --test cli`).
- Check: `cargo test`
- Predecessors: N1 (copy-list owner) and the R tasks that add tests to `tests/cli.rs`.
- Status (2026-12-10): completed; the `Check:` exits 0 (64 unit, 63 CLI passed), with clippy, `cargo fmt --check`, `format:check`, typecheck and `check:repository` at 0. Language names match as whole words (`contains_word`). The token sums moved to `check:repository` (`verifyBenchTokenSums` in `scripts/release.mts`), which reads the report through `readBenchReport` and its generated schema, so the hand-copied Rust structs are gone; a quota-limited task's stored run is now checked too, and the 5 Codex runs measured before the bench recorded the breakdown are named in the output (only `total >= fresh` is checkable for them; M4's Codex rerun records it). The concurrent session-start test asserts the briefing's "codemap indexed 8 source files" and that a later sync finds 8 files and extracts 0. Both `git status` calls run through `Fixture::isolate`. `docs_reference_is_current` fails on a file in `docs/_generated/tools/` that no tool writes and removes it in update mode. The two copy paths left in `plugin_manifests_and_versions_are_consistent` are gone; `check:plugin-copies` owns them. Each repaired check failed on a temporary break, recorded in the commit message.

## N1. One owner for each release gate and each copied fact

- Owner paths: `scripts/release.mts`, `scripts/generate-types.mts`, `.oxlintrc.json`, `schemas/package.json`, `blume.config.ts` (repository identity), `package.json` (scripts), `.github/RELEASING.md`.
- Owners: the generated diagnostics schema (`docs/_generated/tools/diagnostics.output.schema.json`, type `DiagnosticsOutput`); `plugin.json` `repository`; Octokit `paginate`; `~/.claude/rules/typescript.md` (`oxc/no-barrel-file` threshold, re-export and suppression rules); the `oxlint` configuration schema.
- Findings: CONTEXT.md, "N1: release script and tooling".
- Required change:
  - One command owns the self-diagnostics gate. It takes every array field from the diagnostics schema, prints each non-empty list, and fails on any. `release:verify` and both CI diagnostics steps (N2) run it.
  - Stamp the manifests with the hash of every generator input, not only the benchmark report.
  - One owner for the plugin copy list; the test reads it (R9).
  - Check the exit status of `gh run cancel`; derive workflow names from the workflow files and the repository identity from `plugin.json`.
  - Set the `no-barrel-file` threshold the TypeScript rule requires; fail on a missing schema input; reject leading zeros in versions; paginate releases; edit manifests as JSON; make the `server.json` rewrite byte-identical.
  - Correct `.github/RELEASING.md`.
- Preserved behavior: `release:prepare`, `release:verify` and `release:cut` keep their steps.
- Acceptance:
  - Edited 2026-12-10: `npm run release:prepare -- 0.4.0` leaves every version manifest and every plugin copy unchanged; it re-measures the example, so the measured outputs change on each run, and it ends in the diagnostics gate.
  - The gate command lists `src/schema.sql` under `rejected_statements` and exits nonzero until M3's upgrade (Constraint 12, CONTEXT.md "Diagnostics gate").
- Check: `npm run check:plugin-copies && npm run typecheck && npm run lint` (edited 2026-12-10: the planned `release:prepare` check ends in the diagnostics gate, which fails by design until M3).
- Predecessors: K1 (copy list).
- Status (2026-12-10): completed; the `Check:` exits 0. `npm run release:verify -- --allow-dirty` ran every gate through `typecheck` (manifests with three input hashes, `16` plugin copies, `57` library and `49` CLI tests, the plugin validators, Blume) and then failed only at `npm run check:diagnostics` on `src/schema.sql:45`. Probes: a changed `oracle-measurements.json` fails the manifest stamp, a changed Hermes launcher copy fails `check:plugin-copies`, and `01.2.3` is refused. The Claude Code manifest keeps its text version edit, because no TypeScript type can be generated for its SchemaStore schema (`docs/integrations.mdx`).

## N2. Workflows keep inputs out of shell text and run the promised checks

- Owner paths: `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `.github/workflows/docs.yml`.
- Owners: the GitHub Actions hardening guide ("Use an intermediate environment variable"); crates.io Trusted Publishing docs; Cargo's `rust-version` documentation; N1's gate command.
- Findings: CONTEXT.md, "N2: workflows".
- Required change:
  - Pass every expression that carries a dispatch input or a value derived from it through `env:`.
  - CI runs both plugin validators and N1's gate command in place of its own five-list `jq` checks, with the findings printed.
  - The release workflow tests before it publishes and publishes the crate only for a tag; Trusted Publishing fails the job when it fails.
  - `docs.yml` treats only a missing release as "not released yet" and fails on any other error; remove the Rust install it no longer needs.
  - Test `rust-version`, or set it to the toolchain CI tests.
  - Add K2's launcher probe.
- Preserved behavior: every action stays pinned by SHA.
- Acceptance: no `run:` block in `.github/workflows/` holds a `${{ }}` expression whose value comes from an input or a step output derived from one (`grep -F '${{' .github/workflows/*.yml`, each hit reviewed).
- Check: `npm run release:verify -- --allow-dirty`
- Predecessors: N1, K2. M2's push is this task's only run-time test (repository `AGENTS.md`).
- Status (2026-12-10): in_progress; the files are done and only M2's push can prove them. The `Check:` ran every gate to the last and failed only on `check:diagnostics`' `rejected_statements` for `src/schema.sql:46`, the FTS5 statement M3 waits on; `actionlint` exits 0 on the three workflows. Every `${{ }}` in a `run:` block is now a `matrix.target` value the workflow itself defines; the inputs, refs, step outputs, repository name and token reach the shell through `env:`. CI runs: an MSRV job (`cargo +<rust-version> check --all-targets --locked`, the version read from `cargo metadata`; `cargo +1.98.1` passes locally); the Codex plugin's PowerShell launcher with no `codemap` on `PATH` (the same probe passes locally under `pwsh` 7.7.0); and in the docs job `npm run check:repository` (new: the repository-file gates of `release:verify`, with the Claude Code validators from the Agent SDK platform package's pinned `claude` 2.1.337) and `npm run check:diagnostics` in place of the two hand-written five-list checks. `agy plugin validate` stays local-only: no Antigravity installer for a runner was found (`antigravity.google/docs` CLI pages return 404). `release.yml` tests the release ref before it publishes, publishes the release and the crate only for a tag (the `publish_crate` input is removed, and `release:cut` no longer passes it), checks crates.io for a 404 instead of any non-200, and authenticates only through Trusted Publishing; the v0.3.1 run's log shows Trusted Publishing returned the token ("Retrieved token successfully"), so the token fallback was unused. `docs.yml` defers only on a 404 and no longer installs Rust (no docs-build file runs `cargo`).

## N3. Benchmark scripts measure what their fields name

- Owner paths: `scripts/bench-headless-agents.mts`, `scripts/repo-receipt.mts`, `scripts/measure-oracle.mts`, `scripts/report-types.ts`, `scripts/measurement-lookups.ts`.
- Owners: `@anthropic-ai/claude-agent-sdk` 0.3.337 `sdk.d.ts` (`usage`: "Prefer modelUsage for token/cost accounting"); Hermes `hermes_cli/oneshot.py` usage keys; the Antigravity headless docs; Node `util.parseArgs`.
- Findings: CONTEXT.md, "N3: benchmark scripts".
- Required change: take Claude tokens and models from `modelUsage`; count Hermes auxiliary calls and the Antigravity token fields their owners define; give each agent's "turns" its own named unit or one shared definition; grade tests and hubs by path, not by basename or substring, and name the score honestly; do not grade failed runs; fix the receipt's "TRACKED" figure and its language and timing sources; record the codemap binary and the corpus `HEAD`; keep `note` and `quota_limited` on `--merge`; parse arguments with `util.parseArgs` in strict mode; give each repeated constant one owner.
- Preserved behavior: the stored benchmark JSON is unchanged until M4's runs.
- Acceptance:
  - `npm run bench:agents -- --only` with no value exits nonzero without starting a run.
  - `git diff --exit-code -- docs/_generated/headless-agent-benchmarks.json` exits zero after `npm run bench:agents -- --payloads-only`.
- Check: `npm run bench:agents -- --payloads-only && npm run typecheck && npm run lint`
- Predecessors: K1 (the Hermes install call).
- Status (2026-12-10): completed; the `Check:` exits 0, `--only` with no value and an unknown flag exit 1 with `ERR_PARSE_ARGS_*` before any run (`util.parseArgs` `strict`), and the stored report is unchanged and validates against the regenerated schema. Claude tokens come from `modelUsage`, with the init message's model and every model id; Hermes adds its `auxiliary` block and bills `total_including_auxiliary`; Antigravity's totals were wrong: every `headless.md` envelope has `total_tokens = input_tokens + output_tokens` with `cache_read_tokens` inside `input_tokens`, and the runner added the cache reads a second time, so its totals now come from `total_tokens` and its fresh input is `input_tokens - cache_read_tokens`, with a check that fails on any other relation. Each agent's `turns_unit` names what its `turns` counts. `scripts/path-grading.mts` credits a file only when the answer names it unambiguously by path (probed on `packages/react/index.js` and `Pipeline.ts`), and `recall_pct` is now that file-path recall, with the requested count reported in `accuracy_detail`; `graded_against` names the method. Claude runs that did not succeed, Codex runs without a message and Hermes runs that did not complete throw instead of being graded. Runs and reports record the `codemap` binary (`--version` and SHA-256), and the corpus `HEAD` must equal the measured commit. `--merge` keeps `note` and each kept task's `quota_limited`. The corpus identity, the oracle reader and the GitHub repository each have one owner (`visual-widgets.json`, `readOracleReport`, `readGitHubRepository`, which `release.mts` and the receipt now share); the four pipelines are one. The receipt's "TRACKED" is `git ls-files`, its languages come from `codemap project`, and its timing is labelled as the wall time of four CLI calls. Not done: the stored grades cannot be recomputed, because no stored run kept its `answer`, so they wait for M4; `runSequential` stays recursive, because the `perf` category's `no-await-in-loop` has no form for intended sequencing and no rule may be switched off; the receipt images are regenerated in M1.

## N4. Components show only measured, labelled values

- Owner paths: `components/**`.
- Owners: `docs/_generated/visual-widgets.json`, `oracle-measurements.json` and `headless-agent-benchmarks.json` through their generated types; Blume's `footer` configuration in `blume.config.ts`; `components/scripts/format.ts`.
- Findings: CONTEXT.md, "N4: components".
- Required change: label the co-change figure "planted fixture pairs" and keep it out of oracle-recall tables; show agent recall only for runs that carry `graded_against`; remove the unmeasured hardware label and derive the toolchain label; drop the "exact AST graph" claim where the oracle measures less; draw no bar for a measured zero; pair first-edit context with a measurement of the first-edit path or drop the pairing; derive hand-typed values (footer from Blume's config, colours from the theme, payload commands from the bench script).
- Preserved behavior: the interactions (mode buttons, stage selection, task and agent tabs).
- Acceptance: each changed panel is checked in the browser pane on the built site, and no rendered figure lacks a data source (`npm run build`).
- Check: `npm run check && npm run build`
- Predecessors: none.
- Status (2026-12-10): completed; for every figure the current data files can source, the `Check:` exits 0 (`blume check` 0 errors, build exit 0), with typecheck and lint 0. Checked in the browser pane on `blume preview` of the build: the co-change figure sits in its own "Recall of planted fixture pairs" table after a sentence naming its ground truth, and the deck labels it "planted fixture pairs"; the grep co-change row is gone from the oracle table, because its baseline cannot match the fixture (N5 fixes the example). The deck's co-change tab draws its measured 0% bar at width `0%` and the chart draws two zero-height bars (`barPercent` in `format.ts`, which the image generators can share). 11 recall cells read "not graded by the oracle", because no stored run carries `graded_against`; the column names the file-path recall that N3 defines. The hardware row is gone; the toolchain row names `rust-toolchain.toml` and `Cargo.toml` instead of restating their values, because parsing them in a component needs a type predicate or `in` checks that the TypeScript rule forbids. "exact AST graph" and "LLM turns" are gone; cards name each agent's `turns_unit`. The pre-edit stage labels its median "repeat edit" and its note says what the hook adds before a first edit; the post-edit stage claims unresolved imports and boundaries, not cycles; the pipeline's edit mode lights stages 3 to 6 (`inventory::sync_file` walks no tree). The canvas reads `--brand` from the theme; the footer renders `footer.copyright` from `blume.config.ts`, whose unused `footer.links` are removed; the setup badges count the hook events of each manifest (Claude 5, not "6 hooks"). Moved: the payload table's command text restates the bench script's commands, and the report has no field for them, so M1 adds the field with its payload re-measurement; a measured first-edit median needs a new Criterion bench, which N5 adds and M1 runs.

## N5. Images and videos show only what a run measured

- Owner paths: `scripts/generate-marketing-assets.mts`, `scripts/generate-og-images.mts`, `scripts/image-theme.ts`, `examples/agent_vs_codemap.rs`, `benches/codemap.rs`, and the regenerated `public/og/`, `marketing/assets/`, `public/media/`.
- Owners: the three generated data files; `ffprobe` for video durations; `.codemap.toml` for the boundary rule text.
- Findings: CONTEXT.md, "N5: generators".
- Required change: pair each latency with the path it measured; remove the hand-typed violation frame and the "(Auto-Fixed)" text, because the post-edit hook edits nothing; take the race end card's figures from the replayed run; reconcile the two import-edge counts or label each with its scope; read durations with `ffprobe`; remove duplicated icons, bars, URLs and install commands; fail on a missing agent; draw zero as zero; make the example's grep baseline able to match its fixture; give the history fixture and `REACT_COMMIT` one owner.
- Preserved behavior: asset names, sizes and palette.
- Acceptance: each changed card and one frame of each changed video is opened and checked against its data file (`npm run og && npm run marketing:assets`).
- Check: `npm run og && npm run marketing:assets && npm run typecheck`
- Predecessors: N4 for shared figure wording; N3 for `REACT_COMMIT`.
- Status (2026-12-10): completed; the `Check:` exits 0 (`og` 0, `marketing:assets` 0, typecheck 0), with lint, `format:check`, `check:repository`, `cargo clippy`, `cargo test` (64 unit, 63 CLI), `blume check` and `npm run build` at 0. Each changed card and one frame of the race, guardrail, battle, co-change and zero-touch videos was opened and read against the data files. The fabricated violation, the "(Auto-Fixed)" frames, every count-up and the invented finish order are gone; card 07 renders the first `[[boundaries]]` rule of `.codemap.toml` (read through smol-toml and the generated `Config` schema), and the marketing manifest stamps its `config_sha256`, which `release:verify` checks. A new Criterion bench, `hooks/pre_edit_first`, times a first edit with a fresh session each iteration; every "before the first edit" figure uses it, and `pre_edit_repeat` remains only where a repeat edit is meant. The race end card and the vertical short take the replayed run's own figures; video durations and frame rates come from `ffprobe`. The example's co-change baseline is now `git log --name-only --full-diff` per `.ts` file (6/6 pairs, 1 false pair, 6 calls), so it can match its fixture; `benches/support/mod.rs` owns `REACT_COMMIT` and the history fixture, and each run checks the corpus `HEAD` and the fixture's commit count. The map payload uses `hubs.limit` (10), and `bench:agents --payloads-only --merge` re-measured the payloads with `codemap 0.4.0` (blast radius 443 tokens, was 253 from 0.3.1). Interim: the `pre_edit_first` median (76.6 ms) and the example's timings were measured at load averages 9.9 to 13.8 on 14 cores; M1 replaces them before M2's push.

## N6. Docs claim only what the engine does

- Owner paths: `docs/**`, `README.md`, `evals.yaml`, `skills/ast-codemap/SKILL.md` (with its plugin-folder copies), and the comments in `src/lib.rs`, `src/store.rs` and `src/inventory.rs` that name `go.work` or only Claude Code hooks.
- Owners: the code each claim describes; the generated includes under `docs/_generated/`; repository `AGENTS.md`, "Docs".
- Findings: CONTEXT.md, "N6: docs".
- Required change: correct each claim the findings list (post-edit checks, context limits, the Antigravity adapter, transactions, the index lock, git at run time, stale matchers and paths, the untagged v0.4.0 changelog); replace hand-typed counts with generated includes; delete unmeasured speed claims.
- Preserved behavior: page structure and navigation.
- Acceptance: each corrected sentence cites, in the commit message, the code or generated file that backs it (`npm run audit`).
- Check: `cargo test --test cli docs_ && npm run check && npm run validate && npm run audit && npm run format:check`
- Predecessors: R1 to R7, N4, N5, K1, K2.
- Status (2026-12-10): completed; the `Check:` exits 0 (`docs_` 2 passed, `blume check` 0 errors, validate 0, audit 0, `format:check` 0), with clippy 0, `cargo test` 64 + 63 passed, lint 0, `check:repository` 0 and `npm run build` 0; the built pages show the generated `max_chars` sentence and the first-edit median. Each corrected claim and its source is listed in the commit message. The `max_chars` limits are generated into `docs/_generated/_max-chars.md` from `codemap::mcp` and `codemap::render` constants; the hand-typed tool and dialect counts and the unmeasured speed claims ("instant", "in milliseconds", "under two minutes", "zero blind Glob/Grep turns") are removed, and `evals.yaml` names where the medians live instead of restating old values. The benchmarks page no longer states the round bound of the stored Hermes and Codex runs, because no source records the prompt they ran with. Left as found: the `max_chars` defaults in `src/mcp.rs` doc comments, which feed the generated input schemas, restate the constants by hand (`schemars` takes the description from the doc comment).

## N7. The docs build compiles React and builds every time

- Owner paths: `package.json`, `package-lock.json`, `blume.config.ts` (the `react` option only).
- Owners: Blume 2.2.7 `resolveReactCompiler` (`node_modules/blume/dist/cli/chunk-8qc6p7b7.js`) and its message ("Reinstall Blume, or set `react: { compiler: false }`"); npm's dependency placement; Astro's prerender build.
- Findings: CONTEXT.md, "N7: docs build".
- Required change: make `oxc-transform-react` resolvable from `@vitejs/plugin-react` the way Blume's docs prescribe, or set the documented option, and record which with its source; run `npm run build` ten times in the background with each exit status logged, and fix the `ERR_MODULE_NOT_FOUND` failure if it recurs, or record it as unknown with the sources checked.
- Preserved behavior: the built site.
- Acceptance:
  - `npm run build` prints no React Compiler fallback warning.
  - The build log of every run of the loop records its exit status in a file under the scratchpad.
- Check: `npm run build`
- Predecessors: none.
- Status (2026-12-10): completed; `f0449bd` installs `oxc-transform-react` `^0.156.0`, inside `@vitejs/plugin-react` 6.3.1's optional peer range `>=0.152.0 <0.157.0`, as that package's own message prescribes ("Install it in your project"); Blume 2.2.7 and 2.3.0 pin `^0.145.0`, which npm keeps out of `@vitejs/plugin-react`'s reach. Ten sequential `npm run build` runs exited `0` in 6 to 8 s with no fallback warning and no `ERR_MODULE_NOT_FOUND` (statuses in the scratchpad `n7-builds/status.txt`). The intermittent failure is reproduced and explained: three pairs of concurrent builds in this checkout each failed the first build with `ERR_MODULE_NOT_FOUND`, because Astro 7.4.14 empties `dist/` when a build starts (`emptyDir` in `core/build/static-build.js`) and removes `dist/.prerender` after generating pages, so a second build deletes the chunks the first is importing. Blume's `--isolated` shares one `.blume-verify` directory, so it does not separate two verification builds; `AGENTS.md` ("Docs") says to run one build at a time per checkout.

## I1. Project feedback hooks and path-scoped rules

- Owner paths: `.claude/hooks/<Event>/` (runners, actions, cases, generator), `.claude/rules/rust.md`, `hooks.md`, `release.md`, `docs.md`, `AGENTS.md`.
- Owners: `~/.claude/rules/claude-code-hooks.md` (layout, generation, exec form, dispatch proof); `~/.claude/rules/ci.md` (hooked checks run the repository's own commands); `~/.claude/rules/agent-instructions.md` (path-scoped rules, `paths`-only frontmatter); `code.claude.com/docs/en/hooks.md`.
- Findings: CONTEXT.md, "I1: project hooks".
- Required change:
  - `PostToolUse` fixers on the edited file and a `Stop` check, each running a command the repository already defines.
  - The generator writes the `hooks` block of `.claude/settings.json`; the user runs it or applies its output, because a deny rule refuses Claude's edits there (START-HERE.md, constraints).
  - Move the area sections of `AGENTS.md` into path-scoped rules, and keep in `AGENTS.md` each line a session needs before it touches a matching file.
- Preserved behavior: CI stays the merge gate.
- Acceptance:
  - The generator's check mode and the hook cases pass (`node .claude/hooks/generate.mts --check` or the command the generator defines).
  - A `claude -p --debug-file` run shows each hook firing, after the user applies the settings.
- Check: `npm run format:check`
- Predecessors: R5 and K1, which edit `AGENTS.md` first.
- Status (2026-12-10): completed; the `Check:` exits 0, with lint, typecheck and `actionlint` at 0, and `npm run check:hooks` exits 0 (generator check mode, 8 cases) after the user wrote `.claude/settings.json` with `npm run hooks:generate -- --write-settings`. Dispatch proof (`claude -p --model haiku --debug-file`): an `Edit` logged `PostToolUse:Edit [node ${CLAUDE_PROJECT_DIR}/.claude/hooks/PostToolUse/index.mts] finished with status 0 (352ms)` and left `export const after = 1;` formatted, the turn's end logged `Stop [node ${CLAUDE_PROJECT_DIR}/.claude/hooks/Stop/index.mts] finished with status 0 (269ms)`, and an edit that added an unused variable returned `{"decision":"block","reason":"[PostToolUse/lint#oxlint] …"}`, which the session reported back. Earlier proof: Built: `PostToolUse` `lint` (`npm run lint -- --fix` on the edited file) and `format` (`npm run format`, or `rustfmt` with the edition `cargo metadata` resolves), and a `Stop` `typecheck` (`npm run typecheck`, skipped when `stop_hook_active`). The codecs bind the SDK-generated `schemas/claude-code-hooks.schema.json` (now with `StopHookInput`) and `claude-code-tools.schema.json`; findings are LSP `Diagnostic`s. `npm run hooks:generate` writes the registry, each runner, the case list, `ACTIONS.generated.md` and the settings `hooks` block, refusing a folder outside the SDK's `HOOK_EVENTS` and a tool outside `BUILTIN_TOOL_NAMES`. The 8 cases (`node --test .claude/hooks/cases.generated.mts`) pass, each fed to its runner as Claude Code feeds it; the runners take 0.31 s (`PostToolUse`) and 0.21 s (`Stop`). CI's docs job runs `npm run check:hooks`. `AGENTS.md` keeps the lines a session needs before it touches a file; `.claude/rules/rust.md`, `hooks.md`, `release.md` and `docs.md` hold the rest, and a fresh `claude -p` session that read `src/store.rs` quoted the first bullet of `rust.md`.

## S1. Stop parsing SQL

- Owner paths: `src/lang/sql.rs` and `src/resolve/sql.rs` (deleted), `Cargo.toml`, `Cargo.lock`, `src/repo.rs`, `src/inventory.rs`, `src/store.rs`, `src/schema.sql`, `src/render.rs`, `src/mcp.rs`, `src/lang/js.rs`, `src/lang/tags.rs`, `src/lib.rs`, `.codemap.toml`, `tests/cli.rs`, the pages, the skill, the diagrams and the marketing drafts that claimed SQL parsing, and `docs/_generated/` through its generators.
- Owners: `Lang` and `Config` (`src/repo.rs`); `ImportKind` and `SCHEMA_VERSION` (`src/store.rs`); the generated docs (`CODEMAP_UPDATE_DOCS=1 cargo test --test cli docs_reference_is_current`, `npm run types`); the plugin copies (`scripts/release.mts write-plugin-copies`).
- Findings: CONTEXT.md, "S1: SQL parsing".
- Required change: delete the SQL extractor and resolver, `sqlparser`, `Lang::Sql`, `ImportKind::Sql`, the `sql_items` table and the `[sql]` setting with no compatibility path (Constraint 5); raise `SCHEMA_VERSION` to 6; rename the unreleased `diagnostics.rejected_statements` to `parse_errors`, which now holds only recovered syntax errors; keep code-to-`.sql` links (`include_str!`, `sqlx::query_file*!`, `//go:embed`), which resolve against every tracked file; correct every page that claimed SQL parsing.
- Preserved behavior: `.sql` files keep `CODEOWNERS`, history, co-change, `file_context`, `impact` and the pre-edit hook.
- Acceptance:
  - `npm run check:diagnostics` prints "every finding list is empty".
  - `code_links_to_non_code_files_with_owners_context_and_hooks` passes: code links to the `.sql` files, and no symbol comes from them.
- Check: `cargo clippy --all-targets -- -D warnings && cargo test && npm run check:diagnostics`
- Predecessors: none.
- Status (2026-12-10): completed; the `Check:` exits 0 (clippy; 50 unit and 62 CLI tests; "✓ ./scripts/codemap diagnostics --json -> every finding list is empty"), with `cargo fmt --check`, `npm run lint`, `typecheck`, `format:check`, `validate`, `audit`, `check`, `check:hooks` and `check:plugin-copies` at 0. `npm run check:repository` fails only on `marketing/assets/manifest.json`'s `config_sha256`, because `.codemap.toml` lost its `[sql]` table; M1 regenerates `marketing:assets`.

## M1. Re-measure on an idle machine

- Owner paths: `docs/_generated/visual-widgets.json`, `docs/_generated/oracle-measurements.json`, `public/og/`, `marketing/assets/`, `public/media/`, `docs/benchmarks.mdx`.
- Owners: the Criterion book ("benchmarks should be run on a quiet computer"; the `change:` report and its noise threshold); `npm run bench:oracle`; the example `agent_vs_codemap`.
- Findings: CONTEXT.md, "M1: measurements".
- Required change: with `uptime` and the process list recorded before each run, run `cargo bench --bench codemap` twice and keep the result only when Criterion reports no change beyond its noise threshold between the two runs; then run the example with `CODEMAP_WRITE_VISUAL_WIDGETS=1`, `npm run bench:oracle`, `npm run og` and `npm run marketing:assets`, and update the dated statements in `docs/benchmarks.mdx`.
- Preserved behavior: the stored agent benchmark runs.
- Acceptance:
  - `oracle-measurements.json` names the current binary version (`npm run bench:oracle`).
  - The commit message records both `uptime` readings and Criterion's comparison.
- Check: `npm run release:verify`
- Predecessors: every R, N, K and S task.
- Status (2026-12-11): completed; `npm run release:verify -- --allow-dirty` exits 0 ("All verification gates passed for v0.4.0"), and `oracle-measurements.json` names `codemap 0.4.0`. The machine was not quiet for the second run: run 1 started at a 1-minute load of 2.33 and ended at 5.16; run 2 started at 6.90 and ended at 5.48, with a second user session logged in (`uptime`). Criterion, comparing run 2 with run 1 (`--baseline idle1`), found no change for `index/first_sync`, `hooks/pre_edit_repeat` and `history/full_60_commits`, regressions of 2.5% to 5.2% for five benchmarks, and improvements of 10% and 18% for the two `codeowners` benchmarks. The published timings are run 2's, kept on the user's 2026-12-11 instruction "bro fucking finish this" rather than waiting for a quieter machine.

## M2. Push once and follow CI

- Owner paths: none; this task changes files only to fix what CI finds.
- Owners: `~/.claude/rules/verification.md`, "CI"; `~/.claude/rules/ci.md`.
- Findings: CONTEXT.md, "M2: push".
- Required change: confirm that every other session's work is committed, run `git push origin master`, find the run with `gh run list --commit <sha>`, follow it with one background `gh run watch <run-id> --exit-status`, read any failure with `gh run view <run-id> --log-failed`, fix it at its cause and push again.
- Preserved behavior: no force push.
- Acceptance: every job passes on the pushed `HEAD` (`gh run view <run-id>`). Edited 2026-12-10: S1 removed the one expected failure, the `symbols_fts` statement that `sqlparser` rejected.
- Check: `gh run watch <run-id> --exit-status`
- Predecessors: M1.
- Status (2026-12-11): completed; `git push origin master` sent `1cbfedd..669ed83`. CI run `48720529039` failed only `Rust (windows-latest)`, in "Verify the PowerShell launchers (Windows)". GitHub appends `exit $LASTEXITCODE` to a pwsh step, and that step's last probe exits 1 by design. `8f1fd10` ends the step with `exit 0`, and a pwsh 7.7.0 run under the same wrapper shows a failing check still exits 1. CI run `48721593136` on `8f1fd10` passed all five jobs, and the Pages run `48721593059` passed.

## M3. Cut v0.4.0

- Owner paths: the marketplaces (through `release:cut`).
- Owners: `npm run release:cut`.
- Findings: CONTEXT.md, "M3: release". Edited 2026-12-10: the release no longer waits for `sqlparser`, because S1 stopped parsing SQL.
- Required change: after M2's CI run passes, run every gate, then `npm run release:cut`, which tags, publishes and pins the marketplaces (K2).
- Preserved behavior: the release steps `release:cut` already runs.
- Acceptance: the K2 probe prints `codemap 0.4.0` for each plugin folder.
- Check: `npm run release:cut`
- Predecessors: M2.
- Status (2026-12-11): completed; v0.4.0 is published from `84c0a2b`: release run `48772723973` passed, `gh release view v0.4.0` shows 7 assets (published 11:39:31Z), crates.io serves 0.4.0, `docs.yml` run `48775317931` passed, and `bb0e2b2` pins both marketplaces to v0.4.0. The K2 probe printed `codemap 0.4.0` for the claude, codex, antigravity and hermes folders with `PATH=/usr/bin:/bin` and an empty `PLUGIN_DATA`, each downloading `bin/v0.4.0/codemap`. Fixes the cut needed, by `.github/RELEASING.md`: `b383304` (changelog), `c5452ca` (project hooks run on Bash, user 2026-12-11: "BASH MUST LIVE IN THE HOOK"), `9341810` (no benchmark in the release scripts, `~/.claude/AGENTS.md` "Scope"), `527b073` (ETXTBSY in two tests, rust-lang/rust#114554; release run `48751872094` failed on aarch64 Linux), `84c0a2b` (clear an unpublished tag before verify) and `d0449b3` (CI run `48772720435` failed the pin check on the tagged commit, which cannot pin itself).

## M4. Finish the verifier-findings benchmark refresh and verifier run

- Owner paths: `docs/_generated/headless-agent-benchmarks.json`, `.claude/plans/verifier-findings/TASKS.md`.
- Owners: `npm run bench:agents`; `agy` with the `constraint-verifier` agent (`~/.gemini/config/agents/constraint-verifier.md`); `agy usage`.
- Findings: CONTEXT.md, "M4: quotas".
- Required change: when `agy usage` shows quota, rerun the Antigravity rows; after K1, rerun the Hermes rows; when the Codex limit has reset (check at run time), rerun the Codex rows; record each run's reported cost; regenerate the cards; then run the constraint verifier, fix what it reports, and mark `verifier-findings` T12 and T15.
- Preserved behavior: rows that were not rerun keep their values and notes.
- Acceptance: the verifier report ends with `Verdict: PASS` and lists the commands it ran with their exit codes.
- Check: `npm run bench:agents -- --payloads-only && npm run release:verify`
- Predecessors: M2. Blocked on quotas: Gemini models until `2026-12-13T04:37:44Z`, Claude and GPT models until `2026-12-14T16:10:02Z` (`agy usage`, 2026-12-10).
- Status (2026-12-10): pending; blocked: `agy usage` at 22:18 local time shows the Gemini weekly limit at 0% until `2026-12-13T04:37:44Z` and the Claude and GPT weekly limit at 0% until `2026-12-14T16:10:02Z`.
