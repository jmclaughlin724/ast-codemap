# Tasks

Each task is committed locally on `master` when its check passes. The full verification suite runs once, in T15. Facts and evidence are in [CONTEXT.md](CONTEXT.md); authority is in [START-HERE.md](START-HERE.md).

## T1. Type check passes with library checking skipped

- Owner paths: `tsconfig.json`, `package.json` (`types` script), a new `scripts/generate-types.mts`, `docs/_generated/types/`, the three scripts that import generated types, `docs/configuration.mdx`, `docs/mcp-tools.mdx`, `docs/integrations.mdx`.
- Owners: TypeScript `skipLibCheck` (AGENTS.md missing capability six); `compileFromFile` exported by `json-schema-to-typescript` (`node_modules/json-schema-to-typescript/dist/src/index.d.ts`); Oxfmt for formatting.
- Required change:
  - Set `skipLibCheck` to `true`.
  - Generate types as `.ts` files, because `skipLibCheck` also skips project `.d.ts` files. The `json2ts` CLI names directory output `.d.ts`, so `scripts/generate-types.mts` calls `compileFromFile` for each schema under `docs/_generated/**/*.schema.json`, `schemas/manifests/` and the schemas T4 and T5 add, writes `<name>.ts`, and the `types` script runs it and then `oxfmt docs/_generated/types`.
  - Update every import and every `AutoTypeTable path` to the `.ts` files; delete the `.d.ts` files.
  - Rewrite the `tsrs` bullet in `docs/integrations.mdx` to state the setting and its reason.
- Preserved behavior: `npm run types` stays the one command CI and the build call. Edited 2026-12-09: root type names follow `compileFromFile`, which drops the `Schema` suffix the CLI added (`ImpactOutput`, not `ImpactOutputSchema`); every import and `AutoTypeTable name` was updated.
- Acceptance:
  - `npx tsrs -p . --noEmit` exits zero.
  - A type error inside a generated `.ts` file fails `npx tsrs -p . --noEmit` (prove once by a temporary edit, then revert).
  - `./scripts/codemap diagnostics --json` reports no unresolved imports.
- Check: `npm run types && npx tsrs -p . --noEmit`
- Predecessors: none.
- Status (2026-12-09): completed; `npm run types && npx tsrs -p . --noEmit` exit 0; a temporary type error in a generated file made `tsrs` exit 2; `codemap diagnostics` reports no unresolved imports.

## T2. Hooks declare the tools they act on

- Owner paths: `hooks/hooks.json`, `hooks/codex-hooks.json`, `docs/integrations.mdx`, `src/hooks.rs` (doc comments only), `tests/cli.rs` if it reads the hook files.
- Owners: Claude Code hook `matcher` (`code.claude.com/docs/en/hooks.md`); Codex hooks (`learn.chatgpt.com/docs/hooks`); AGENTS.md constraint seven and missing capability one.
- Required change:
  - `hooks/hooks.json`: `"matcher": "Edit|Write"` on the `PreToolUse` and `PostToolUse` groups.
  - `hooks/codex-hooks.json`: an anchored literal matcher for `apply_patch` on `PostToolUse`. Read the Codex hooks page first and quote the sentence that defines matcher syntax in the commit message.
  - Remove the `sh -c` wrapper and the `${PLUGIN_ROOT:-.}` fallback if the Codex page documents direct expansion of `PLUGIN_ROOT` in `command`; if it documents none, keep the command, and add the quoted limitation to `docs/integrations.mdx` in T14.
  - Correct the three places in `docs/integrations.mdx` that describe an omitted matcher as intended.
- Preserved behavior: `edited_file` in `src/hooks.rs` still selects the typed input per tool name; the hooks still return nothing for a tool they do not own.
- Acceptance:
  - Both plugin validators exit zero.
  - A `claude -p` session with `--plugin-dir .` and `--debug-file` shows no `pre-edit` hook start for a `Read` call and one for an `Edit` call.
- Check: `claude plugin validate --strict --profile directory . && cargo test --test cli`
- Predecessors: none.
- Status (2026-12-09): completed; `claude plugin validate --strict --profile directory .` exit 0 and `cargo test --test cli` passed; a `claude -p --plugin-dir` debug log shows `PreToolUse:Edit` and `PostToolUse:Edit` hook runs and none for `Read`. The Codex `sh -c` wrapper was removed: `codex-rs/hooks/src/engine/command_runner.rs` at `rust-v0.175.0` runs `command` through a shell.

## T3. Ajv runs in strict mode from one module

- Owner paths: a new `scripts/validators.mts`, `scripts/repo-receipt.mts`, `scripts/release.mts`, `scripts/bench-headless-agents.mts`, `package.json`, `docs/integrations.mdx`.
- Owners: `Ajv` and `Ajv2020` (`ajv`); `ajv-formats` for `int64`, `double` and `uri`; Ajv's `formats` option for names no package defines.
- Required change:
  - `scripts/validators.mts` constructs the two Ajv instances once, without `strict: false`, registers `ajv-formats`, declares `uint` and `uint32` as known formats through the `formats` option, and exports each compiled validator with its generated type. The three scripts import validators from it and construct no Ajv instance.
  - Add `ajv-formats` to `devDependencies`.
  - Record in `docs/integrations.mdx` that no upstream package defines the schemars integer formats, with the `schemars` source line and the `ajv-formats` format list as evidence.
- Preserved behavior: every current validation still runs; a schema mismatch still throws with Ajv's error text.
- Acceptance:
  - No `strict: false` remains under `scripts/`.
  - Running the scripts prints no "unknown format" line.
- Check: `npm run marketing:receipt -- --all-presets && npm run bench:agents -- --payloads-only`
- Predecessors: T1.
- Status (2026-12-09): completed; `npm run marketing:receipt -- --all-presets && npm run bench:agents -- --payloads-only` exit 0 with no "unknown format" line; `grep` finds no `strict: false` under `scripts/`. The draft-07 instance also declares the `example` keyword, which the MCP registry schema uses and strict mode rejects.

## T4. One declaration per repo-owned TypeScript output

- Owner paths: `scripts/bench-headless-agents.mts`, `scripts/generate-og-images.mts`, `scripts/generate-marketing-assets.mts`, `scripts/release.mts`, `blume.config.ts`, a new `scripts/report-types.ts`, `schemas/package.json`, `schemas/`.
- Owners: `scripts/report-types.ts` declares the benchmark report, the OG manifest and the marketing manifest; `ts-json-schema-generator` (already used in `schemas/package.json`) generates their JSON Schemas; `scripts/validators.mts` compiles them; `plugin.json`, validated by the Agent Plugins schema, supplies the version.
- Required change:
  - Declare the three shapes once as interfaces, with the agent-id and task-id lists declared once and used everywhere. Include `note` and `quota_limited`, which the stored JSON already holds.
  - Add a `generate:reports` script in `schemas/package.json` that writes `schemas/headless-agent-benchmarks.schema.json`, `schemas/og-manifest.schema.json` and `schemas/marketing-manifest.schema.json`.
  - Delete the Zod report schemas, the duplicate interfaces, the partial copies in both generators, `BenchStampedManifestSchema`, and all four `CargoMetadataSchema` copies. Readers validate with the generated schema; the version comes from `plugin.json`.
  - GitHub responses in `release.mts`: replace the hand-written Zod shapes with `@octokit/rest` typed calls, authenticated with the token `gh auth token` prints, held in memory only.
- Preserved behavior: the stored benchmark JSON validates unchanged; `--merge` keeps `note` and `quota_limited`; the release checks compare the same values.
- Acceptance:
  - `docs/_generated/headless-agent-benchmarks.json`, `public/og/manifest.json` and `marketing/assets/manifest.json` validate against their generated schemas.
  - `zod` has no import under `scripts/` or in `blume.config.ts` except for Antigravity and Hermes output, which T7 owns.
  - Edited 2026-12-09: the byte-identical `--merge` criterion moved to T6, because every run re-measures the payloads and no path merges without running an agent until T6 adds one.
- Check: `npm --prefix schemas run generate && npm run types && npm run typecheck`
- Predecessors: T1, T3.
- Status (2026-12-09): completed; `npm --prefix schemas run generate && npm run types` exit 0 and every gate of `npm run release:verify -- --allow-dirty` passed (the docs gates were rerun after a corrupted `docs/integrations.mdx` from T2 was repaired). Report schemas live in `schemas/reports/`; the release stamp fails closed and `published_at` is read alone (T13 items done here); a read-only Octokit probe returned runs, jobs and the latest release.

## T5. The Rust example measures, declares its schema, and guesses nothing

- Owner paths: `examples/agent_vs_codemap.rs`, `Cargo.toml` (dev-dependencies if needed), `schemas/visual-widgets.schema.json`, `docs/_generated/visual-widgets.json`, `components/VisualOverview.astro` (the `hot` mapping only).
- Owners: `schemars::JsonSchema` derive (already a dependency) for the widgets schema; the codemap library calls the example already makes (`render::impact`, `render::repo_map`, `inventory::sync`, the store) for every measured value; Criterion's `target/criterion` tree for timings.
- Required change:
  - Derive `JsonSchema` on the widget structs and write the schema beside the JSON when `CODEMAP_WRITE_VISUAL_WIDGETS` is set.
  - Stop reading the headless JSON: delete the `Headless*` structs and move every string that combines both files into the components (T10).
  - Emit the measured values the image generators need and nothing holds today: import-edge count, dependents per top hub, type-only imports excluded from cycle checks, coupling degree and shared revisions for the top pair, direct against barrel-routed dependents, and timings for the calls the cards quote.
  - Build the micro-benchmark list by reading `target/criterion`, not from a typed list of ids.
  - Remove the fixed dependent-count guard, the second repository entry, and the `hot` DOM ids. Replace each silent default with an error.
- Preserved behavior: the report printed to stdout keeps its five sections; `tests/cli.rs` still passes.
- Acceptance:
  - `docs/_generated/visual-widgets.json` validates against `schemas/visual-widgets.schema.json`.
  - The example file contains no struct that reads `headless-agent-benchmarks.json`.
  - Deleting one `estimates.json` makes the example exit non-zero with the `cargo bench --bench codemap` hint.
- Check: `CODEMAP_WRITE_VISUAL_WIDGETS=1 cargo run --release --example agent_vs_codemap && cargo clippy --all-targets -- -D warnings`
- Predecessors: T1.
- Status (2026-12-09): completed; `CODEMAP_WRITE_VISUAL_WIDGETS=1 cargo run --release --example agent_vs_codemap` and `cargo clippy --all-targets -- -D warnings` exit 0; with one `estimates.json` moved away the example exits 1 with the `cargo bench --bench codemap` hint. The widgets JSON holds numbers only and validates against `schemas/reports/visual-widgets.schema.json`. Not measurable through a public API: type-only edges excluded from cycles (`Graph.out` is private), a co-change partner in the depth-1 React fetch, barrel-routed dependents (depth only).

## T6. The benchmark script writes only what it measured

- Owner paths: `scripts/bench-headless-agents.mts`, `docs/benchmarks.mdx`.
- Owners: `git grep` output measured in `measurePayloadBpe`; `codemap map --json` (`RepoMapOutputSchema.indexed_files`); `SDKAssistantMessage` content blocks from `query()` for tool calls; `ThreadItem` events from `runStreamed()`; `ThreadOptions.model`.
- Required change:
  - Blast-radius default payload: write the measured bytes and tokens.
  - Edited 2026-12-09: `corpus.indexed_files` is the sum of `languages` in `codemap project --json` (`map --json` counts only parsed files); `corpus.repo` is the named constant `REACT_REPO` beside `REACT_COMMIT`, because the corpus has no remote and its identity is configuration, not a measurement.
  - `AGENT_META.cli` names the runner that actually runs. Claude `tool_calls` counts `tool_use` blocks. The Codex record holds no model unless one is passed to `startThread`; the report type makes `model` optional and the deck prints it only when present.
  - Each `catch` that discards an error either reports it and fails the run, or logs it with the command, for cleanup steps that must not mask the first failure.
  - Hermes plugin install uses the one form `hermes plugins install --help` documents for a local directory.
- Preserved behavior: the A/B structure, prompts, grading and isolation flags stay as they are.
- Added 2026-12-09 (from T4): `--payloads-only --merge` writes the measured payloads into the stored report and keeps every agent entry, `note` and `quota_limited` included.
- Acceptance:
  - No numeric literal in `measurePayloadBpe` or the report builder stands for a measured quantity.
  - `--payloads-only` prints the measured blast-radius bytes, and they equal the byte length of `git -C target/bench/react grep -n Pipeline`.
  - After `--payloads-only --merge`, the `agents` object of the stored report is unchanged (compare with `git show HEAD:docs/_generated/headless-agent-benchmarks.json`).
- Check: `npm run bench:agents -- --payloads-only`
- Predecessors: T3, T4.
- Status (2026-12-09): completed; `npm run bench:agents -- --payloads-only` exit 0 and prints the measured blast-radius bytes, equal to `git -C target/bench/react grep -n Pipeline | wc -c`; after `--payloads-only --merge` the `agents` object equalled the committed one (then the file was restored). Swallowed errors now fail or log with their command; Hermes installs the plugin through one form, the `file://` Git URL of the working tree (`hermes plugins install --help`: "Git URL, or owner/repo shorthand").

## T7. Antigravity and Hermes output is read by its real field names

- Owner paths: `scripts/bench-headless-agents.mts`, `docs/integrations.mdx`.
- Owners: the Antigravity Python SDK (`google-antigravity`, `response.usage_metadata`) if it exposes usage for a headless run; otherwise the real `agy -p --output-format json` object and the real Hermes `--usage-file`, captured once each.
- Required change:
  - Read the Antigravity SDK and CLI documentation for a usage field on the print-mode result. The 2026-12-09 error object already shows `conversation_id`, `response`, `num_turns` and `usage` with token counts in the CLI JSON; if a successful run carries the same fields, read them and delete the transcript scan and the mtime search.
  - Capture one successful output from each CLI, declare its fields in `scripts/report-types.ts`, validate with the generated schema, and delete every alternate-name chain, `?? 0` default and the reconciliation heuristic.
  - Record in `docs/integrations.mdx` that neither tool publishes a schema, with the captured field list and the CLI version as evidence.
- Preserved behavior: the metrics each runner reports keep their meaning.
- Acceptance:
  - No `??` chain over alternate field names remains in either runner.
  - A captured output file from each CLI validates against its generated schema.
- Check: `npm run bench:agents -- --only antigravity,hermes --tasks blast_radius --merge`
- Predecessors: T4, T6. The Antigravity capture needs Gemini quota, which `agy usage` shows returning on `2026-12-13`; Hermes does not wait for it.
- Status (2026-12-09): completed; One captured `agy -p --output-format json` result, its four transcript steps, and one Hermes usage file each validate against the schemas generated from `scripts/report-types.ts`; no alternate-name chain, mtime search or `?? 0` default remains. `hermes --safe-mode` needs an explicit model, so the default run reuses the codemap run's provider and model (tested: exit 0). The Antigravity capture used `claude-sonnet-5-5-low` because the Gemini quota is 0% until 2026-12-13.

## T8. OG cards render from the generated data

- Owner paths: `scripts/generate-og-images.mts`, `public/og/`.
- Owners: `docs/_generated/visual-widgets.json` (`measured`, `benchmarks.tasks`, `benchmarks.micro`, `overview.stages`) and `docs/_generated/headless-agent-benchmarks.json`, read through the T3 validators and the generated types.
- Required change: replace the stat-row literals, the five accuracy rows and their badges, the task count and the accuracy range with values looked up by `id` (throw when a record is missing). Delete a figure that neither file holds.
- Preserved behavior: card layout, sizes and file names.
- Acceptance:
  - The script holds no literal that restates a value in either JSON file.
  - The manifest hash equals the SHA-256 of the benchmark JSON (`npm run release:verify -- --allow-dirty` prints "benchmarks sha256 match").
- Check: `npm run og`
- Predecessors: T4, T5.
- Status (2026-12-09): completed; `npm run og` exit 0; the benchmarks card shows widget values (12 -> 148, 0 -> 8, 2 -> 10, 3% -> 100%, 0 -> 6, "3-task aggregate"); only layout literals remain.

## T9. Marketing assets render from the generated data

- Owner paths: `scripts/generate-marketing-assets.mts`, `marketing/assets/`, `public/media/`.
- Owners: the same two JSON files as T8; the values T5 adds for the figures that had no source.
- Required change:
  - One lookup block at the top of the file reads both JSON files and computes each derived value (ratios, percentages, speed-ups) once; every card, slide and frame renderer takes its figures from it.
  - Work through the builders in file order: the eight cards, the four slides, the eight frame renderers. After each, run the script and open the PNG or one frame.
  - Delete `buildCard08TeamRoi` and its outputs unless every cell can be computed from the benchmark JSON alone. Delete each remaining claim with no source.
  - Build the `public/media` copy list from `videoSpecs`.
- Preserved behavior: asset names, sizes, palette and layout.
- Acceptance:
  - A search of the file for digits inside string literals finds only layout values, labels and ordinals; each survivor is listed in the commit message with its reason.
  - `npm run marketing:assets` exits zero and the manifest validates.
- Check: `npm run marketing:assets`
- Predecessors: T4, T5.
- Status (2026-12-09): completed; `npm run marketing:assets` exit 0 (11 PNGs, 8 MP4s, 6 GIFs); the manifest hash equals the SHA-256 of the benchmark JSON; four rendered PNGs and a race frame were checked against values computed from the JSON. The ROI card (card 08) is deleted because its cells assumed 20 tasks per developer per day, which no file holds. Remaining digit literals are palette, layout, ordinals, URLs, asset names and ffmpeg arguments.

## T10. Components run typed scripts and show only measured values

- Owner paths: `components/VisualPipelineChart.astro`, `components/VisualOverview.astro`, `components/BenchmarkDeck.astro`, new modules under `components/scripts/`.
- Owners: Astro processed `<script>` modules (type-checked by `astro check` inside `npm run check`); the generated types for both JSON files.
- Required change:
  - Move each `is:inline` block into a TypeScript module the component loads with a processed `<script>`, typed by the generated types, with no fallback object for missing data.
  - `BenchmarkDeck.astro`: delete the simulator, its slider and its scaled readouts; delete the hardware label unless T5 emits it; derive the agent order and task tabs from the data.
  - `VisualOverview.astro`: own the stage-to-node mapping here; build the strings that combine both files (turn range, payload sizes).
- Preserved behavior: the interactions that remain (mode buttons, stage selection, task tabs, agent tabs) work as before; `tests/cli.rs` still finds every language name.
- Acceptance:
  - No `is:inline` script remains in the three files.
  - `npm run check` exits zero, and a deliberate wrong field name in one module makes it fail (prove once, then revert).
  - In the built pages, each interaction updates its panel, checked in the browser pane.
- Check: `npm run check && npm run build`
- Predecessors: T1, T4, T5.
- Status (2026-12-09): completed; `npm run check && npm run build` exit 0 on the T10 files; a wrong field name in `components/scripts/overview-content.ts` failed `npm run check` with ts(2551) and was reverted; no `is:inline` in the three components; no `NaN`, `undefined` or `Infinity` in the built pages; each interaction was checked in the browser pane.

## T11. Explain the Claude codemap-mode token count

- Owner paths: `scripts/bench-headless-agents.mts` (only if the cause is in the runner), [CONTEXT.md](CONTEXT.md).
- Owners: the `SDKMessage` stream of `query()`: per-message `usage` on assistant messages and the final `SDKResultMessage`.
- Required change: run the Claude blast-radius task once in codemap mode with every message's type, usage and tool name logged to the scratchpad. One run cost `$6.06` on 2026-12-09 (CONTEXT.md, "Claude codemap-mode tokens"); this task may spend up to two such runs. State the cause with the log line that shows it, or record "cause unknown" with the log.
- Preserved behavior: the stored benchmark JSON is restored byte for byte after the run.
- Acceptance: CONTEXT.md states the cause with its evidence, and the runner is fixed when the cause is in it.
- Check: `git diff --exit-code -- docs/_generated/headless-agent-benchmarks.json`
- Predecessors: T2, T6.
- Status (2026-12-09): completed; `git diff --exit-code -- docs/_generated/headless-agent-benchmarks.json` exit 0. Cause and evidence are in CONTEXT.md ("Claude codemap-mode tokens: cause found"); the runner now sets `ENABLE_CLAUDEAI_MCP_SERVERS=false`, and a logged rerun read the cached prefix on the second call.

## T12. Refresh the stored benchmark numbers

- Owner paths: `docs/_generated/headless-agent-benchmarks.json`, `public/og/`, `marketing/assets/`, `docs/benchmarks.mdx`.
- Owners: `scripts/bench-headless-agents.mts`.
- Required change: after T11 explains the Claude count, ask the user for a go-ahead with the measured per-run cost of each agent, because a full run across four agents and three tasks spends an amount this plan cannot state in advance. On a yes, run the benchmark, then `npm run og` and `npm run marketing:assets`, and update the dated statements in `docs/benchmarks.mdx`.
- Preserved behavior: none of the stored numbers change before the go-ahead.
- Acceptance: the stored payload figures equal what `npm run bench:agents -- --payloads-only` prints, and both manifests report a matching benchmark hash.
- Check: `npm run bench:agents -- --payloads-only && npm run og && npm run marketing:assets`
- Predecessors: T6, T7, T8, T9, T11.
- Status (2026-12-09): in_progress; blocked on the Codex usage limit (resets 2027-01-05), the Antigravity Gemini quota (resets 2026-12-13, user decision to refresh then), and Hermes's install scanner (CONTEXT.md, "T12 refresh"). Done: all six Claude runs and the payloads refreshed (`fda7435`); OG and marketing assets regenerated from the refreshed data; every docs figure renders from data; `npm run release:verify -- --allow-dirty` runs in T15.

## T13. Release script, CI and build inputs use their owners

- Owner paths: `scripts/release.mts`, `.github/workflows/ci.yml`, `schemas/package.json`, `build.rs`, `scripts/codemap.ps1`, `scripts/install.ps1`, `antigravity/ast-codemap/scripts/codemap.ps1`.
- Owners: the changelog schema exported by `blume` (`blume/schema`); `git ls-files` for the tracked-file list; the `rust-v0.175.0` tag of `openai/codex`; `std::fs::read_dir` over `schemas/` for `build.rs`.
- Required change:
  - `release.mts`: find JavaScript files with `git ls-files` for every JavaScript extension; fail on a corrupted stamp; read `published_at` only (the last two landed in T4).
  - Edited 2026-12-09: the changelog check keeps only the existence test and its creation hint. `cargo test` (`tests/cli.rs`, "frontmatter must declare") and `blume audit` already validate the frontmatter, and `blume/schema` exports a schema but no frontmatter parser, so reading it in the script would add a parser of its own.
  - Edited 2026-12-09: the Antigravity copy list stays explicit. A same-path derivation would also overwrite `antigravity/ast-codemap/plugin.json` and `README.md`, which differ from the root files on purpose.
  - `ci.yml`: the JavaScript-file check covers the repository, like the release check.
  - `schemas/package.json`: fetch the Codex schemas from the tag; regenerate; `cargo test` shows whether the Rust types changed.
  - `build.rs`: discover the schema files it compiles.
  - PowerShell: replace the `[Uri]` and `[char[]]` casts and the empty `catch` with forms that need none, in all three files. Edited 2026-12-09: the checksum line is split on one space (`Split(' ', 2, …)`), the separator `sha256sum` writes in `release.yml`; an untyped array argument did not split in a `pwsh` test, and tab-separated lines are no longer accepted.
  - The `Cargo.toml` and `.claude-plugin` version edits stay line-based; T14 records that Cargo has no built-in command for it.
- Preserved behavior: `release:prepare`, `release:verify` and `release:cut` keep their steps; the launchers resolve a binary as before.
- Acceptance:
  - `npm run release:prepare -- <current version>` reports every manifest unchanged.
  - The Windows job's PowerShell diagnostics step in `ci.yml` passes on the next authorized push.
- Check: `npm run release:prepare -- 0.4.0 && npm run typecheck && cargo build`
- Predecessors: T4.
- Status (2026-12-09): completed; `npm run release:verify -- --allow-dirty` passed every gate ("All verification gates passed"). Codex schemas regenerated from `rust-v0.175.0` with no content change; `build.rs` discovers `schemas/*.schema.json`; the PowerShell snippets were run in `pwsh`. The launcher itself cannot run on macOS (`cmd.exe`), so the Windows CI job proves it on the next authorized push.

## T14. Each missing-capability entry quotes its evidence

- Owner paths: `docs/integrations.mdx`.
- Owners: the upstream page or pinned source file each bullet names.
- Required change: for every bullet under "Verified missing native upstream capabilities", open the source, add a verbatim quotation and a URL or `file:line`, and delete a claim whose source does not say it. Add the entries T2, T3, T7 and T13 produce. Remove the entries T1 makes untrue.
- Preserved behavior: the section keeps one bullet per upstream owner.
- Acceptance: every bullet holds a quotation and a locator, and `npm run audit` exits zero.
- Check: `npm run validate && npm run audit`
- Predecessors: T1, T2, T3, T7, T13.
- Status (2026-12-09): completed; `npm run validate && npm run audit` exit 0; every bullet under "Verified missing native upstream capabilities" holds a verbatim quotation and a locator (35 quotations rechecked with `grep -F` against the fetched sources). Follow-ups applied: SchemaStore's Claude Code plugin and marketplace schemas are downloaded and validated in `release.mts`; `AgyPrintResult` gained the documented optional `error`, `structured_output` and `json_schema`; the Codex matcher is the anchored literal `^apply_patch$` (restored on 2026-12-09 after the second verifier audit, per AGENTS.md "anchor Codex literals").

## T15. Full verification and verifier verdict

- Owner paths: none; this task changes files only to fix what it finds.
- Owners: the canonical commands in AGENTS.md; the `constraint-verifier` agent.
- Required change: run the whole suite unfiltered, run the fixed-string scans of AGENTS.md Gate three over `git ls-files -co --exclude-standard`, then run `agy --agent constraint-verifier --mode plan -p "<full re-audit request>"`. Use the agent's own model when `agy usage` shows Gemini quota; otherwise pass a Claude model and say so in the report. Fix each violation it reports and run it again.
- Preserved behavior: no check is narrowed, skipped or filtered. Edited 2026-12-09: this is the plan's one full-gate `Check:` line; the other tasks name targeted checks (`~/.claude/rules/verification.md`, the no-repository-wide-suite bullet).
- Acceptance: the verifier's report lists the commands it ran with their exit codes and ends with `Verdict: PASS`.
- Check: `npm run release:verify`
- Predecessors: T1 to T14.
- Status (2026-12-09): in_progress; All gates exit 0 on the committed tree. Blocked: the constraint-verifier runs through `agy`, whose Gemini quota is 0% until 2026-12-13 and Claude/GPT quota 0% until 2026-12-14 (`agy usage`, 2026-12-09); rerun it then with the prompt that asks for outside-sandbox builds. Open decisions for the user: Hermes usage type, an independent oracle for the codemap "100%" figures, and recorded tool steps for the race video.

## T16. Measure codemap against an independent oracle and show that measurement

- Owner paths: `scripts/measure-oracle.mts`, `scripts/report-types.ts` (`Oracle*`, `RunMetrics`), `examples/agent_vs_codemap.rs`, `scripts/bench-headless-agents.mts`, every consumer of accuracy figures (components, OG and marketing generators, docs, product descriptions).
- Owners: the TypeScript compiler API (`preProcessFile`, `resolveModuleName`, AST) for the import graph and declarations; each package's own `jest --listTests` for test files; the corpus's `yarn@1.22.22` workspace install for package links.
- Required change: `docs/_generated/oracle-measurements.json` owns every accuracy figure (codemap and each grep or glob baseline against the oracle set); `visual-widgets.json` keeps only performance; the bench grades agent answers against the oracle and records `graded_against`; consumers show codemap's precision and recall against the oracle and show agent recall only for graded runs.
- Preserved behavior: performance figures, the coupling fixture and token measurements are unchanged in meaning.
- Acceptance: no figure shows codemap at 100% unless the measured value is 1.0 in `docs/_generated/oracle-measurements.json` as `npm run bench:oracle` writes it, and each accuracy figure names its ground truth.
- Check: `npm run bench:oracle && npm run typecheck && npm run lint && npm run build`
- Predecessors: T5, T6.
- Status (2026-12-09): completed; oracle owns every accuracy figure (codemap 149/160 dependents, 8/19 tests, 21/32 Environment, 7/10 hubs; precision 1.0); widgets hold timings only; bench grades against the oracle; agent recall hidden until runs carry `graded_against`; `npm run typecheck`, `npm run lint`, `npm run build`, `cargo test --test cli` exit 0

## T17. Record bench tool steps and replay them in the race video

- Owner paths: `scripts/bench-headless-agents.mts` (`runClaude`), `scripts/report-types.ts` (`RunStep`), `scripts/generate-marketing-assets.mts` (`raceProgress`).
- Owners: the Claude Agent SDK's assistant messages (`message.id`, `content[].tool_use`, `usage`).
- Required change: each model call records its tools, input tokens and `elapsed_ms`; `duration_ms` is wall time on the same clock; the race video replays the steps at their measured times.
- Preserved behavior: the other agents' metrics.
- Acceptance: the race shows no step, time or token count that the stored run does not hold.
- Check: `npm run marketing:assets`
- Predecessors: T9.
- Status (2026-12-09): completed; `35121df`, `67ebd8a`, `d8fe626` (Claude blast-radius pair rerun: default 6 calls in 39.6 s, codemap 2 calls in 20.8 s).

## T18. Replace helpers with native calls and remove duplicates

- Owner paths: every script and component module.
- Owners: Node (`execFile`, `node:timers/promises`, `node:path` `posix`), ECMA-402 (`Intl.NumberFormat`, `Intl.Segmenter`), takumi (`image` accepts bytes), Octokit, oxfmt's `format()`.
- Required change: a function that only forwards to a native call is replaced by that call; each duplicated constant, lookup, palette, builder and gate command has one owner.
- Preserved behavior: the same figures; Intl formatting changes are listed in the T18 commit messages.
- Acceptance: no helper wraps a single native call, and no logic exists twice.
- Check: `npm run typecheck && npm run lint`
- Predecessors: T15.
- Status (2026-12-09): completed; `55fbc37`, `b1e7e11`, `748c936`, `52e59dd`, `41f0c0a`, `72988af`.

## T19. Fix the codemap misses the TypeScript oracle found

- Owner paths: `src/graph.rs`, `src/lang/js.rs`, `src/inventory.rs`, `src/render.rs`, `tests/cli.rs`, `docs/how-it-works.mdx`, `docs/usage-guide.mdx`.
- Owners: the TypeScript import graph and each package's `jest --listTests` in `scripts/measure-oracle.mts`; Jest's default `testMatch` and `testPathIgnorePatterns` (`jest-config` 30.4.2, `build/index.js` lines 115 and 116); oxc 0.160 (`ParserReturn::is_flow_language`, `oxc_parser` `src/lib.rs` line 223).
- Required change: a pure barrel is checked against every origin that reaches it; in a package that depends on `jest`, a file that Jest's default `testMatch` selects is a test; a Flow file that oxc rejects reports the reason `flow`.
- Preserved behavior: precision 1.0 for dependents, direct importers and symbols.
- Acceptance: `npm run bench:oracle` reports the codemap recall for dependents and covering tests as 1 in `docs/_generated/oracle-measurements.json`.
- Check: `cargo test && npm run bench:oracle`
- Predecessors: T16.
- Status (2026-12-09): in_progress; dependents 160 of 160 (`d9b54e6`), covering tests 19 of 19 with 1 false hit (`__tests__/test-utils/validateNoUseBeforeDefine.ts`, which that package's `scripts/jest/main.config.js` excludes and codemap does not read). Open: 12 declarations in Flow files, which oxc 0.160 does not parse (`oxc_parser` `src/diagnostics.rs` line 102); `swc_ecma_parser` 48.1.1 with its `flow` feature parsed 904 of the 910 rejected files in a probe, and adopting it is the user's decision.
