# Context

Facts this plan depends on. Each cites what the planning session read or ran on 2026-12-09 unless a row says otherwise. Line numbers refer to commit `42f83c0`; they move as tasks land, so tasks cite symbols.

Edited 2026-12-10: the hook files named under "Hooks" moved in `0320798` to `claude/ast-codemap/hooks/hooks.json` and `codex/ast-codemap/hooks/hooks.json`, and the Hermes install block in "T12 refresh" is fixed by `hermes/ast-codemap/` (`cda81a3`). Facts re-derived on 2026-12-10 are in [`.claude/plans/audit-2026-12-10/CONTEXT.md`](../audit-2026-12-10/CONTEXT.md).

## Rules that changed during the previous session

`~/.gemini/config/AGENTS.md` was rewritten on 2026-12-09 at 00:26 (file timestamp). Three changes decide tasks here:

- **`skipLibCheck`.** Missing capability 6 now reads: "set `skipLibCheck: true`, the `tsc --init` default (TypeScript 6.0.3) … Keep project-owned types in `.ts` files, because it skips project `.d.ts` files too." Constraint 4 no longer lists `skipLibCheck: true` as an escape hatch. The earlier handoff forbade it; the rules file is newer.
- **Hook matchers.** Constraint 7 now ends: "Never omit a hook `matcher` to avoid regex: an omitted matcher runs the hook on every tool call." Missing capability 1 adds: "Claude Code reads `Edit|Write` as an exact-string list", and for Antigravity and Codex "use one exact literal tool name per group … never alternation, and never omit it."
- **Verifier runs commands.** `agents/constraint-verifier.md` now lists `run_command` and says: "never repeat an exit code from the parent's message, because a relayed result is a claim."

## State at commit `42f83c0`

| Check                                                                          | Result                                                                                | Source                                                    |
| ------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `cargo fmt`, `clippy`, `test`, `build --release --locked`, `publish --dry-run` | exit 0                                                                                | `npm run release:verify -- --allow-dirty` log, 2026-12-09 |
| `npx oxfmt --check`, full `npx oxlint …` command                               | exit 0                                                                                | same log                                                  |
| Both `claude plugin validate` commands, `agy plugin validate`                  | exit 0                                                                                | same log                                                  |
| `npm run doctor`, `check`, `validate`, `build`, `audit`                        | exit 0                                                                                | same log                                                  |
| `./scripts/codemap diagnostics --json`                                         | no findings                                                                           | same log                                                  |
| `npx tsrs -p . --noEmit`                                                       | exit 2; every error is under `node_modules/{@vercel/functions,astro,blume,unstorage}` | same log, counted with `grep`                             |

The CI `docs` job runs `npx tsrs -p . --noEmit` (`.github/workflows/ci.yml`, step "Verify zero .mjs scripts, Oxfmt, Oxlint, and tsrs"). The commit before the checkpoint had no such step (`git show d01e8f6:.github/workflows/ci.yml`), and CI passed there (`gh run list`). The job fails on the next push until T1 lands.

## Findings confirmed against the code

An explorer subagent opened each cited location and quoted it; the planning session spot-checked the rows marked "read".

### Hooks

- `hooks/hooks.json`: no group has a `matcher` (read).
- `hooks/codex-hooks.json`: no matcher; each command is `sh -c '"${PLUGIN_ROOT:-.}/scripts/codemap" hook --agent codex …'`. No `PreToolUse` group exists, although `src/hooks.rs` has a Codex pre-edit handler.
- `src/hooks.rs`, `edited_file`: returns a path only for tool names `Edit` and `Write`; the Claude and Codex handlers return without output for any other tool. With no matcher, Claude Code starts the launcher on every tool call.

### Ajv

- The three scripts construct `new Ajv2020({ strict: false, allErrors: true })` (and `new Ajv(…)` for draft-07).
- Formats in the schemas they compile: `uint`, `uint32`, `int64`, `double`, `uri` (`grep` over `docs/_generated/tools/*.schema.json`, `docs/_generated/config.schema.json`, `schemas/manifests/*.json`).
- `ajv-formats` 3.0.1 (installed through `@modelcontextprotocol/sdk`) defines `int64`, `double` and `uri`, not `uint` or `uint32` (`Object.keys(require("ajv-formats/dist/formats.js").fullFormats)`).
- `schemars` emits `uint32` for `u32` (`schemars-1.2.3/src/json_schema_impls/primitives.rs`, `unsigned_impl!(u32 => "integer", "uint32")`).
- Ajv's `formats` option accepts `true` for a format name (`node_modules/ajv/dist/core.d.ts`, `formats?: { [Name in string]?: Format }`; `types/index.d.ts`, `AddedFormat = true | …`). A format set to `true` is known and not validated (`lib/vocabularies/format/format.ts`, `invalidFmt`).

### Schema owners and copies

| Data                                             | Written by                                               | Hand-written copies of its shape                                                                                                                                                                 |
| ------------------------------------------------ | -------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `docs/_generated/headless-agent-benchmarks.json` | `scripts/bench-headless-agents.mts`, `persistCheckpoint` | Zod schemas and four duplicate interfaces in the same file; partial Zod copies in `generate-og-images.mts` and `generate-marketing-assets.mts`; serde structs in `examples/agent_vs_codemap.rs`. |
| `docs/_generated/visual-widgets.json`            | `examples/agent_vs_codemap.rs`, `write_visual_widgets`   | None in TypeScript; the components infer types from the JSON import. The Rust structs have no `JsonSchema` derive.                                                                               |
| `public/og/manifest.json`                        | `scripts/generate-og-images.mts`                         | `OgManifestSchema` there; `BenchStampedManifestSchema` in `release.mts`.                                                                                                                         |
| `marketing/assets/manifest.json`                 | `scripts/generate-marketing-assets.mts`                  | `MarketingManifestSchema` there; `BenchStampedManifestSchema` in `release.mts`.                                                                                                                  |
| Crate version                                    | `Cargo.toml`                                             | `CargoMetadataSchema` in `release.mts`, `generate-og-images.mts`, `generate-marketing-assets.mts`, `blume.config.ts`.                                                                            |

`tests/cli.rs` already fails when a manifest version differs from `Cargo.toml` (message ".claude-plugin/marketplace.json plugin version must match Cargo.toml"). `components/Footer.astro` and `components/Logo.astro` already read the version from `plugin.json`.

### Benchmark script

- `measurePayloadBpe`: `default_bytes: 81600` and tokens computed as `81600 ×` measured density; the measured `brGrep.bytes` is never written. The other two payloads use measured bytes.
- Report `corpus`: `repo: "facebook/react"` and `indexed_files: 4584` are literals.
- `AGENT_META.cli` says `claude -p` and `codex exec`; both now run through SDKs. `model: "codex"` is a literal. Claude `tool_calls` is `num_turns - 1`.
- Agent ids and task ids are written out in types, arrays, enums, guards and record keys.
- `note` (on the Codex agent) and `quota_limited` exist in the stored JSON, but no code writes them; a `--merge` run strips `note`. `components/BenchmarkDeck.astro` now prints `ag.note`.
- Antigravity runner: tries `conversation_id ?? conversationId`, `response ?? text ?? result`, `name ?? tool_name ?? function.name`; falls back to the newest directory under `~/.gemini/antigravity-cli/brain` by transcript mtime.
- Hermes runner: every usage field optional with `?? 0`, and a `< 10` reconciliation heuristic. Plugin install tries a local path, then `file://`, then the GitHub slug.
- Fourteen `catch` blocks discard their error (worktree cleanup, Hermes gateway and plugin commands, version detection, transcript line parsing).

### Image generators

- `generate-og-images.mts` reads only the headless JSON. Literals at the stat row and the accuracy rows repeat values that `visual-widgets.json` holds, and three disagree with it: "21 tests" (measured suites: 8), `14.3` / "3 -> 21" (measured `0.0`, "0 / 8 suites"), `3.2` (measured `2.6`). The card says "4-task aggregate"; the report has three tasks.
- `generate-marketing-assets.mts` (4366 lines) reads only agent aggregates from the headless JSON, in one card. Every other figure is a literal across eight card builders, four slides and eight video renderers. Sampled literals fall into three groups: present in the JSON files (for example `455`, `19899`, `378667`, `2436`, the Claude blast-radius run values), present but stale (hook `4.1 ms` against measured `3.98`; cold index `868 ms` against `778.29`), and absent (AST edge count, skipped type imports, per-hub caller counts, coupling percentages, the ROI table, "7 read-only MCP tools").
- The list of five videos copied to `public/media` is a literal.

### Rust example

- `if true_deps.len() != 148` guards the dependent count.
- Serde structs `HeadlessDoc` … `PayloadCount` read the headless JSON.
- Nine Criterion ids are typed twice (lookup and `MicroBench.name`).
- Silent defaults: `unwrap_or(u32::MAX)`, `map_or(0, …)`, `unwrap_or(0)`, `unwrap_or_default()`.
- The second `OverviewRepo` says "measured on ast-codemap"; nothing measures that repository.
- `hot:` holds DOM ids that `components/VisualOverview.astro` also lists.

### Components

All three keep their logic in `<script is:inline>` blocks that parse a serialized JSON block; that code is not type-checked. `BenchmarkDeck.astro` holds the simulator constants, the "Apple M4 Max" label, a literal agent order and literal task tabs.

### Other

- `.github/workflows/ci.yml` checks only `scripts/*.mjs`; `release.mts` `findForbiddenMjsFiles` walks the repository.
- `schemas/package.json` `generate:codex` fetches seven URLs from the `main` branch of `openai/codex`. The tag `rust-v0.175.0` exists (`gh api repos/openai/codex/git/matching-refs/tags/rust-v0.175`).
- `build.rs` lists nine schema files by hand.
- `docs/integrations.mdx`, "Verified missing native upstream capabilities": no bullet quotes upstream text; several cite a path without a line.
- `release.mts`: changelog frontmatter is read by line scanning, while `blume` exports `./schema` (`node_modules/blume/package.json`); GitHub responses are parsed with hand-written Zod schemas; `cargo --list` shows no `set-version` subcommand, so nothing in Cargo rewrites the version line.

## Session findings that are not verifier findings

- **Claude codemap-mode tokens.** The smoke run of 2026-12-09 through `query()` reported `751869` fresh input tokens, `0` cached, three turns, `$6.0571` (saved in the session scratchpad, not in the repository). The stored record for the same task has `10890` fresh and `35297` cached. Default mode in the same run: `79966` fresh, `252580` cached, eleven turns, `$0.7745`. The session's `system/init` event listed 25 built-in tools and 7 codemap tools and one connected MCP server; the session-start hook prints about 18 KB. Cause unknown.
- **Claude codemap-mode tokens: cause found (T11, 2026-12-09).** The account's claude.ai connector MCP servers connected after the first model call, and with `ENABLE_TOOL_SEARCH=false` their tool definitions entered the second request. Evidence: a logged Opus run showed two model calls with `cache_creation_input_tokens` of `61834` and then `689990`, `cache_read_input_tokens` `0`, with tool results of only `7189` and `16564` characters between them; the same run on Haiku with a debug file gave `61864` then `690043`, and its debug log shows the plugin server connected at `06:16:17.624` and fifteen `claude.ai …` servers (`transport: claudeai-proxy`) connected from `06:16:18.324`. Default mode is unaffected because `strictMcpConfig` excludes them. Fix: the runner sets `ENABLE_CLAUDEAI_MCP_SERVERS=false`, which the Claude Code environment-variable reference describes as "Set to `false` to stop Claude Code from fetching claude.ai MCP servers". With it, the Haiku run's second call read `61863` cached tokens and created `11303`, and the debug log has no `claudeai-proxy` line. Spend: one Opus run (`$6.06`) and two Haiku runs (`$0.71`, `$0.005`).
- **Stale payloads.** `npm run bench:agents -- --payloads-only` measures the blast-radius hook at `253` tokens and `1122` bytes and symbol lookup at `865` tokens; the stored JSON says `455`, `2070` and `1161`. `--payloads-only` writes nothing.
- **Blast-radius default payload (found in T6, 2026-12-09).** The stored report says `81600` bytes and `19899` tokens for the default payload; `docs/benchmarks.mdx` labels that row "Repo-wide `Grep` + direct reads". The script never computed it. The measured `git -C target/bench/react grep -n Pipeline` output is `12216` bytes and `2979` tokens (`npm run bench:agents -- --payloads-only`), so the token ratio against the hook payload is about `12` to one, not `44`. T12's refresh changes that row, its label and every "44×" claim.
- **T12 refresh (2026-12-09).** `npm run bench:agents -- --only claude,codex,hermes --merge` refreshed all six Claude runs (aggregate −53.3%, ratio 2.14) and the payloads (blast-radius default `12216` bytes). Codex failed with "You’ve hit your usage limit. Try again at Jan 5th, 2027 12:36 AM."; its stored rows and `note` stay. Hermes failed at `hermes plugins install --enable file:///…/ast-codemap`: Hermes's install scanner returned "Decision: BLOCKED — Blocked (community source + dangerous verdict, 40 findings). --force does not override a dangerous verdict." Its two CRITICAL findings are the `description` at `schemas/manifests/mcp-registry-server.schema.json:16` (the upstream MCP registry schema's injection example `';rm -rf ~/Development'`) and the same text in the generated `docs/_generated/types/mcp-registry-server.schema.ts`. The scanner is a security control (`plugins.scan_on_install` in the user's Hermes `config.yaml`), so the run did not bypass it; the stored Hermes rows stay. The same block applies to any Hermes user who installs this repository as a plugin from this commit on.
- **Upstream audit of the third verifier audit (2026-12-09).**
  - Criterion: `book/src/user_guide/csv_output.md` calls the JSON files "private implementation details" and `raw.csv` "suitable for external tools to depend on"; `csv_output` is not a default feature (`criterion-0.8.2/Cargo.toml:61`). The example now reads `raw.csv`; its medians equalled Criterion's own `median.point_estimate` for all nine benchmarks on a run of 2026-12-09.
  - That run took 349 s at a load average of about 47 on 14 cores (Chrome, a VM and a `cargo` from toolchain 1.100.0 outside this session), and its medians were several times the stored ones (`index/first_sync` 4231 ms against 778 ms). The stored `visual-widgets.json` was kept; `cargo bench --bench codemap` followed by the example must be rerun on an idle machine before those figures change.
  - Antigravity: `headless.md` documents `--output-format stream-json` events, including `tool` steps with `tool_name` and `tool_info`; the runner now reads those instead of the undocumented `transcript.jsonl`. A capture on 2026-12-09 validated against the generated schema; a full benchmark run waits for quota.
  - Claude Code: `plugins/loading.md` reads the manifest's `version` before the marketplace entry's, so the marketplace entry no longer carries one.
  - Verifier sandbox: `antigravity.google/docs/sandbox.md` lets an outside-sandbox request run without a pause when a `command` allow rule covers it; the next verifier prompt asks for that.
  - Not settled by an upstream source: Hermes publishes no usage-file schema (`_USAGE_KEYS` in `hermes_cli/oneshot.py`); the codemap "100%" figures need an independent oracle; the race video's steps need a recorded tool sequence. These wait for the user's decision.
  - Quota on 2026-12-09 (`agy usage`): Gemini models 0% weekly until 2026-12-13, Claude and GPT models 0% weekly until 2026-12-14, so the verifier cannot run before then.
- **Criterion rerun for the new widget shape (2026-12-09).** `cargo bench --bench codemap` ran in 240 s with load averages of 6.48 at the start and 28.54 at the end (`uptime`), and the earlier `raw.csv` files had already been overwritten. Against the previous medians the new ones range from 0.34× (`history/full_60_commits`) to 2.94× (`hooks/post_edit_unchanged`), so these timings carry the noise of a shared machine. `visual-widgets.json` was regenerated from them because its schema changed; rerun the benches and the example on an idle machine before a release.
- **Antigravity quota.** `agy usage`: Gemini models weekly limit `0%`, reset `2026-12-13T04:37:44Z`; Claude and GPT models `31%` weekly. The 2026-12-09 audit therefore ran with `--model claude-opus-5-5-high`.
- **Formatter coverage.** `npx oxfmt` reports "Expected at least one target file" for `.astro` paths; the components are not format-checked.
- **Live React receipt.** `npm run marketing:receipt -- --preset react` prints one cycle and 158 unresolved imports for the React corpus and truncates long hub paths in the text receipt.

## Rejected approaches

- **Generate a JSON Schema for the Claude result or the Codex events.** `ts-json-schema-generator` 2.10.0 renders `NonNullable<BetaUsage[K]>` string unions as `{ "type": "object" }` and fails on the Zod-inferred `ContentBlock` (`Unknown node of kind "ThisType"`). Both runners use the SDK runtime instead (user decision of 2026-12-08 for Codex).
- **`strictMcpConfig` together with a plugin.** The CLI probe of 2026-12-09 showed `mcp_servers: []` with `--strict-mcp-config --plugin-dir`; without it, only the plugin's server connects.
- **Pre-release schema generator.** Running an unpinned pre-release through `npx` was denied by the session's permission classifier.
