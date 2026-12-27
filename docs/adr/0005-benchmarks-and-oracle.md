# ADR-0005: Benchmarks and the accuracy oracle

## Status

Accepted, 2026-12-11.

## Code

`benches/`, `examples/agent_vs_codemap.rs`, `components/benchmarks/`, `components/shared/measurements.ts`, `docs/_generated/`, `schemas/reports/`

The Rust benchmark and example remain available. The oracle and agent sections document past measurements. They are not setup steps or prerequisites for ordinary changes.

## Context

The docs site, the images and the README show figures that the benchmark programs measure. A figure is credible only when its corpus is fixed, its ground truth is independent of codemap, and every baseline is graded the same way.

## Decisions

### Corpus and fixtures

- `hooks/pre_edit_batch` preflights an Oxcgen publication with the current file hash and a null preimage for the new file. Each target must independently produce a finding when broken, malformed requests must be rejected, and the measured proposal must pass before and during timing.
- Call totals require a count for every completed run in that mode. Cards and tables distinguish measured zero, missing calls and partial coverage. They do not infer tool calls from token counts.

- The corpus is `grafana/grafana` at `GRAFANA_COMMIT` (`f293200029fa95d6a11f2e41be737520e671df44`, 25,920 tracked / 18,472 AST-indexed files across TypeScript, Go, JavaScript, Python, and SQL), in `target/bench/grafana`, paired with `microsoft/vscode` at `VSCODE_COMMIT` (`2d5ea84cb35cb9b98c2db8ce48f7eb68ef22192f`, 22,639 tracked / 17,365 AST-indexed files) for resource-footprint and differential-sync scaling tiers. A checkout at another commit is an error, because every figure names the commit.
- History is measured on a generated fixture, `target/bench/history-fixture`, because the Grafana benchmark corpus is a `--depth 1` shallow clone. Commit `i` changes `src/mod_{i % COUPLED_PAIRS}.ts` and `src/schema_{i % COUPLED_PAIRS}.sql` together, so the coupled pairs are known by construction. A fixture with another commit count is an error.
- `benches/support.rs` holds the shared Grafana and history fixtures (`autobenches = false` in `Cargo.toml`). `examples/agent_vs_codemap.rs` includes it with `#[path]`, so the bench and the example build each fixture from one definition. The previous instruction counter required Valgrind. The [manual macOS workflow](../../.github/workflows/benchmarks.yml) runs Criterion on the selected revision. With `compare_master`, it measures `origin/master` first, using separate corpus directories and a shared baseline on one machine. Criterion’s [5% noise threshold](https://docs.rs/criterion/0.8.2/criterion/struct.Criterion.html#method.noise_threshold) controls reporting. A reported slowdown does not itself fail the workflow; inspect the comparison before claiming parity.
- Criterion medians come from `raw.csv`, which the Criterion book documents as the stable machine-readable output and whose JSON neighbours it calls private (`book/src/user_guide/csv_output.md`). `Cargo.toml` enables the `csv_output` feature for this. Run `cargo bench --bench codemap` before the example, because the example reads `target/criterion`.

The earlier instruction counts remain useful for interpreting the 0.5.5 changelog. Run `50451207023` compared `1a86c7c` with `0ffab00`. Recording pending findings raised `sync one_file_changed` from 1,373,044,863 to 8,194,357,603 instructions. Reporting three indirect imports and their owners raised `hook post_edit_unchanged` from 4,468,615,746 to 7,861,924,664. The current Mac checks measure elapsed time.

### Ground truth

- The accuracy snapshot grades codemap against an oracle that shares no code with codemap: `tsrs`'s TypeScript 7 compiler API (`tsrs/sync` `API`, `createSnapshot`, `Program.getResolvedModuleFromModuleSpecifier`, `createModuleResolver`, and `tsrs/ast`) decides the import graph and declarations, and the Jest of each package decides which files are tests (`jest --listTests`). `docs/_generated/oracle-measurements.json` owns every accuracy figure; `visual-widgets.json` holds timings only. The co-change figure is graded against the planted pairs of the fixture instead.
- The oracle reads a rebuilt index (`codemap index --full`). codemap keeps the import resolution of a file until the file, a `package.json` or a tsconfig changes, and installing `node_modules` changes none of them.
- Install the corpus workspace dependencies (`pnpm install --frozen-lockfile --ignore-scripts` in `target/bench/grafana`) before the oracle runs, because TypeScript resolves workspace package names and Jest runs `jest --listTests --json` only when `node_modules` links exist.
- The oracle covers what codemap's symbol search covers (`src/lang/js.rs`): one declaration per top-level binding name, without imports or CommonJS require bindings, and the non-private methods, accessors and function-valued properties of top-level classes. It reads only the files that `tsrs` parses as JS or TS, and names each file by its real path (`fs.realpathSync`).
- The oracle discovers TypeScript's supported script extensions directly from `tsrs`'s `parseJsonConfigFileContent` over a virtual probe directory containing one unique-stem entry per corpus extension, avoiding any hand-maintained extension list and excluding `.json` and `.tsbuildinfo`.
- Symbol lookup matches a case-insensitive substring, as codemap's FTS5 trigram index does. Hubs are ranked by direct importers, against codemap's PageRank.
- The blast-radius searches leave the target out, because the target matches its own stem and no agent lists a file as its own dependent.

### Baselines and grading

- The searches that an agent runs without codemap are graded against the same oracle: `git grep`, `git ls-files`, a search for the target's file stem across the corpus and inside the target's top-level directory, and one `git log --full-diff` per `.ts` file for co-change.
- A single figure compares codemap with the best baseline: the highest recall, then the fewest false positives (`bestBaseline`). codemap is never set against the weakest search.
- A search that retrieved nothing has precision 0, the information-retrieval convention. An empty truth set is an error.
- The headless benchmark runs each agent in an isolated temporary git worktree, once with its own tools and once with the codemap MCP server. It grades each answer by file-path recall against the oracle, never against codemap's own output. A count that a task asks for goes to `accuracy_detail` and not into the recall.
- A run graded against codemap's own output measures nothing, so it shows no recall, and an average uses only runs that one grader graded.
- Every figure comes from the data files. A value that no file records reads `NOT_RECORDED` on a page or fails an image generator. A step that is not measured, such as the install, shows no time.

### Agent runs

- The benchmark ran agents concurrently via `Promise.all` with per-agent mode ordering where required: Antigravity runs `default` before `codemap` because toggling the global plugin state cannot overlap across modes, and Hermes runs `codemap` before `default` per task so `default` reuses the provider and model reported by `codemap`. No recursive `runSequential` workaround or `eslint/no-await-in-loop` rule override is used.
- Claude Code tokens come from `modelUsage`, which covers every model call, and not from `result.usage`, which covers the main loop only (`sdk.d.ts`: "Prefer modelUsage for token/cost accounting"). The Claude run uses `systemPrompt: { type: "preset", preset: "claude_code" }`, derives `disallowedTools` from canonical `BUILTIN_TOOL_NAMES` (allowing only `Read`, `Glob`, `Grep`, `ToolSearch`), and disables account claude.ai connectors via both `settings: { disableClaudeAiConnectors: true }` and `ENABLE_CLAUDEAI_MCP_SERVERS=false`.
- Codex runs stage `codex/ast-codemap/` (including `hooks/hooks.json` and a staged plugin-local `codemap-bin`) into an isolated `CODEX_HOME`, configure `mcp_servers["ast-codemap"]`, pass `sandboxMode: "read-only"`, `approvalPolicy: "never"`, `webSearchMode: "disabled"`, `networkAccessEnabled: false`, and `threadSource: "bench"`, reject unexpected `file_change` items, and account for `cache_write_input_tokens` and `reasoning_output_tokens` alongside `input_tokens`, `cached_input_tokens`, and `output_tokens`.
- Each recorded Claude Code step holds the input tokens of one model call and no output tokens, because the SDK's assistant messages carry the usage at message start; the result message holds the run's output total.
- Antigravity's `usage.input_tokens` counts uncached input tokens disjoint from `usage.cache_read_tokens`, with `usage.total_tokens == input_tokens + output_tokens` and thinking tokens inside `output_tokens` (`antigravity.google/docs/cli/headless.md`, verified on `agy 1.5.30`); total session tokens are therefore `input_tokens + output_tokens + cache_read_tokens`. Antigravity publishes no JSON Schema (`https://antigravity.google/schemas/v1/headless.json` returns HTTP 404). In `agy 1.5.30`, plugin MCP tools are lazy-loaded via `call_mcp_tool` (`tool_info.parameters.ServerName`) rather than listed eagerly in `init.tools`. Antigravity benchmark worktrees stage the plugin at `.agents/plugins/ast-codemap/`, isolate `default` baseline runs from global user plugins, preflight both modes with `agy plugin list --json`, and assert `codemapCalls === 0` in `default` mode and `codemapCalls > 0` in `codemap` mode.
- Relativize corpus and home paths before writing JSON reports so no private host path is committed. Committed snapshots require schema and corpus parity, valid semver `<= release`, token arithmetic, all-or-none token breakdowns, exact `completed_task_count` and visible disclosure notes on any `quota_limited` task. A new full capture must additionally fail closed without an exact `codemap <version>`, zero `quota_limited` tasks, complete token breakdowns, `graded_against` and numeric `recall_pct`. A release must not trigger a paid capture.
- Hermes bills on `total_including_auxiliary`, because the main-loop keys leave out auxiliary calls such as title generation (`NousResearch/hermes-agent@v1.1.0` `hermes_cli/oneshot.py`, the source of the checked-in `schemas/manifests/hermes-usage.schema.json` projection). Its `input_tokens` is the uncached input (`agent/turn_usage.py`).
- Hermes benchmarks stage the native unified `hermes/ast-codemap` plugin (`plugin.yaml`, `__init__.py`, `desktop/plugin.js`, `skills/ast-codemap/SKILL.md`, a staged plugin-local `codemap-bin`) into isolated profiles (`codemap-bench-default` with `plugins.enabled: []` and `codemap-bench-codemap` with `plugins.enabled: [ast-codemap]`) using the exact same prompt in both modes because the native plugin resolves the workspace root automatically.
- A plugin folder holds no `Cargo.toml`, so its launcher runs the version-matched `codemap` on `PATH`. The benchmark puts the measured binary first on `PATH`.
- Child processes get a 256 MiB output limit (`MAX_OUTPUT_BYTES`), because the 1 MiB default of `execFile` is too small for corpus listings and agent streams.
