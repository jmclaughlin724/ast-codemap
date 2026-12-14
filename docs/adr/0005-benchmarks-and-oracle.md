# ADR-0005: Benchmarks and the accuracy oracle

## Status

Accepted, 2026-12-11.

## Code

`benches/`, `examples/agent_vs_codemap.rs`, `scripts/measure-oracle.mts`, `scripts/bench-headless-agents.mts`, `scripts/measurement-lookups.ts`, `scripts/report-types.ts`, `components/scripts/`

## Context

The docs site, the images and the README show figures that the benchmark programs measure. A figure is credible only when its corpus is fixed, its ground truth is independent of codemap, and every baseline is graded the same way.

## Decisions

### Corpus and fixtures

- The corpus is `facebook/react` at `REACT_COMMIT`, in `target/bench/react`. A checkout at another commit is an error, because every figure names the commit.
- History is measured on a generated fixture, `target/bench/history-fixture`, because the React corpus is a `--depth 1` shallow clone. Commit `i` changes `src/mod_{i % COUPLED_PAIRS}.ts` and `src/schema_{i % COUPLED_PAIRS}.sql` together, so the coupled pairs are known by construction. A fixture with another commit count is an error.
- `benches/support/mod.rs` holds both fixtures. `examples/agent_vs_codemap.rs` includes it with `#[path]`, so the bench and the example build each fixture from one definition.
- Criterion medians come from `raw.csv`, which the Criterion book documents as the stable machine-readable output and whose JSON neighbours it calls private (`book/src/user_guide/csv_output.md`). `Cargo.toml` enables the `csv_output` feature for this. Run `cargo bench --bench codemap` before the example, because the example reads `target/criterion`.

### Ground truth

- `scripts/measure-oracle.mts` grades codemap against an oracle that shares no code with codemap: `tsrs`'s TypeScript 7 compiler API (`tsrs/sync` `API`, `createSnapshot`, `Program.getResolvedModuleFromModuleSpecifier`, `createModuleResolver`, and `tsrs/ast`) decides the import graph and declarations, and the Jest of each package decides which files are tests (`jest --listTests`). `docs/_generated/oracle-measurements.json` owns every accuracy figure; `visual-widgets.json` holds timings only. The co-change figure is graded against the planted pairs of the fixture instead.
- The oracle reads a rebuilt index (`codemap index --full`). codemap keeps the import resolution of a file until the file, a `package.json` or a tsconfig changes, and installing `node_modules` changes none of them.
- Install both yarn workspaces of the corpus before the oracle runs (`target/bench/react` and `target/bench/react/compiler`), because TypeScript resolves a workspace package name only through the link that the package manager creates.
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

- Agents run concurrently via `Promise.all` (`scripts/bench-headless-agents.mts`) with per-agent mode ordering where required: Antigravity runs `default` before `codemap` because toggling the global plugin state cannot overlap across modes, and Hermes runs `codemap` before `default` per task so `default` reuses the provider and model reported by `codemap`. No recursive `runSequential` workaround or `eslint/no-await-in-loop` rule override is used.
- Claude Code tokens come from `modelUsage`, which covers every model call, and not from `result.usage`, which covers the main loop only (`sdk.d.ts`: "Prefer modelUsage for token/cost accounting"). The Claude run sets `ENABLE_CLAUDEAI_MCP_SERVERS=false`, because the account's claude.ai connectors otherwise connect after the first model call and put every connector tool definition into the next request.
- Each recorded Claude Code step holds the input tokens of one model call and no output tokens, because the SDK's assistant messages carry the usage at message start; the result message holds the run's output total.
- Antigravity's `total_tokens` is `input_tokens + output_tokens`, with cache reads in `input_tokens` and thinking tokens in `output_tokens` (`antigravity.google/docs/cli/headless.md`). Antigravity publishes no JSON Schema, so `scripts/report-types.ts` declares its stream from the field tables of that page and a captured run (`finished_reason` appeared with `agy 1.5.27` on 2026-12-09). Antigravity benchmark worktrees stage the plugin at `.agents/plugins/ast-codemap/`, isolate `default` baseline runs from global user plugins, and preflight both modes with `agy plugin list --json`.
- Benchmark and oracle scripts relativize corpus and home paths (`sanitizeHostPaths`) before writing JSON reports so no private host path is committed. `verifyBenchmarks` in `scripts/release.mts` validates committed snapshot invariants (schema, corpus parity, valid semver `<= release`, token arithmetic, all-or-none token breakdowns, exact `completed_task_count`, and visible disclosure notes on any `quota_limited` task) without coupling every release to external paid LLM quotas, while `verifyFreshBenchmarks` (`npm run check:benchmarks:fresh`, also invoked at the end of a full `npm run bench:agents` capture) fails closed on exact `codemap <version>`, zero `quota_limited` tasks, complete token breakdowns, `graded_against`, and numeric `recall_pct`.
- Hermes bills on `total_including_auxiliary`, because the main-loop keys leave out auxiliary calls such as title generation (`hermes_cli/oneshot.py`, Hermes Agent v0.22.4). Its `input_tokens` is the uncached input (`agent/turn_usage.py`).
- `hermes --safe-mode` disables every plugin and MCP server, and no flag subtracts toolsets. `--safe-mode` also implies `--ignore-user-config`, so no profile model applies. The default run therefore passes the provider and model that the codemap run of the same task reported, and the codemap run goes first.
- A plugin folder holds no `Cargo.toml`, so its launcher runs the version-matched `codemap` on `PATH`. The benchmark puts the measured binary first on `PATH`.
- Child processes get a 256 MiB output limit (`MAX_OUTPUT_BYTES`), because the 1 MiB default of `execFile` is too small for corpus listings and agent streams.
