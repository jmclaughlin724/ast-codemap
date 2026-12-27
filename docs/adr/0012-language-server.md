# ADR-0012: Language server

## Status

Accepted, 2026-12-11.

## Code

`src/lsp.rs`

## Context

`codemap lsp` reports a file's unresolved imports and boundary violations as diagnostics when an editor opens or saves the file. Its service wiring, its choice between pull and push diagnostics and its detached refresh request follow Oxc's `oxc_language_server` (MIT; `LICENSE-oxc` ships with the crate).

## Decisions

- Diagnostics describe the saved file, because the index reads files from disk. The server takes no `didChange`, so a diagnostic carries no `version`.
- The server uses pull diagnostics only when the client pulls and also supports `workspace/diagnostic/refresh`; otherwise it publishes them. A save or a config change republishes every open document in one batched sync per repository (`batch_diagnostics`), because it can change what resolves in any of them.
- After sync, read findings and the indexed hash in one SQLite snapshot. Compare the saved bytes with that hash even for an empty report. Retry mismatches up to `READ_ATTEMPTS` times. An excluded file has no indexed row and receives no diagnostics.
- The index counts lines from 1 and ends a line at `\n`. LSP counts from 0, also ends a line at a lone `\r`, and measures a column in UTF-16 code units (`line_range`).
- `tower-lsp-server` runs handlers concurrently (`transport.rs`, `buffer_unordered`). Each push checks the open document’s latest stamp under the lock and releases it before awaiting delivery. On the current-thread runtime, the pinned client clones a fresh sender for each request (`service/client.rs`, `Client::call`). Each `futures-channel` sender has a guaranteed slot, so the message enters the FIFO before waiting for a flush. Recheck this ordering if the runtime or transport changes.
- A second `initialize` that arrives while the first runs gets the first call's answer. The framework runs such a call, and resets its state to uninitialized when that call fails (`service/layers.rs`, `InitializeService::call`), which would refuse every later request. LSP 3.17 allows one `initialize`.
- The framework answers every request that arrives before `initialize`, so a handler that finds no client support reports a defect.
- The refresh request runs detached, because the client may answer it only after it pulls again from this server, and awaiting it would hold a request slot for that whole round trip.
- The process exits with code 1 when the session ends without a `shutdown` request, as LSP requires.
