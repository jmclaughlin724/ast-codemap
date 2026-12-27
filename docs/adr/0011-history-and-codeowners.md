# ADR-0011: Commit history and CODEOWNERS

## Status

Accepted, 2026-12-11.

## Code

`src/history.rs`, `src/owners.rs`, `src/repo.rs`

## Context

codemap reports hotspots, main developers, logical coupling and code owners. Each follows a published method so that its figures compare with the tools people already use. [`.claude/rules/rust.md`](../../.claude/rules/rust.md) owns how concurrent history updates count each commit once.

## Decisions

### History

- Reuse counts only while the shallow boundary commits and effective mailmap entries are unchanged. Recheck both inputs with HEAD and the counting parameters before publishing a prepared history update.

- History is measured as code-maat measures it: non-merge commits on HEAD's history, authors through `.mailmap` (`%aN`), revisions per file, the main developer by revisions (`main-dev-by-revs`), and logical coupling (`coupling`) over commits with at most `max_changeset_size` files. The coupling degree is shared revisions over the pair's average revisions, truncated to a whole percent. `min_revs` is compared with the unrounded average.
- `codemap init` writes code-maat's documented coupling defaults: `--min-revs 5 --min-shared-revs 5 --min-coupling 30 --max-coupling 100 --max-changeset-size 30`.
- A pure `git mv` moves the history of a file to its new path without counting the mover as an author, unless the contents also changed. Commits are processed oldest first, and simultaneous same-commit renames (including swaps and chains) are applied atomically per commit in both in-memory `Counts` (using `authors_by_path` and `neighbors` adjacency indexes for $O(\deg)$ renames) and SQLite (`migrate_sqlite_renames`).
- The counts extend from the stored head only when it is an ancestor of HEAD, persisting `history_capped` in `meta` across incremental updates and retrying CAS writes up to 3 times on concurrent history-head advances. A stored head that git pruned after a rewrite has no merge base, so the counts are rebuilt. Any other failure of the traversal is an error (gix `merge_base`: "Traversal failures are returned as errors").

### CODEOWNERS

- CODEOWNERS follows GitHub's "About code owners": the first of `.github/CODEOWNERS`, `CODEOWNERS` and `docs/CODEOWNERS` is used; the last matching pattern wins; a pattern with no owners leaves its files unowned; `#` starts a comment, also after the owners. GitHub does not support `!` negation, `[ ]` ranges or `\#` escapes, so a line that uses one is skipped as an error.
- Every owner is `@user`, `@org/team` or an email. `\ ` escapes a space in a pattern.
- Patterns follow gitignore rules, except that a non-directory pattern whose last segment has `*` or `?` (other than `**`) owns matching files only, not the contents of matching directories.
- A CODEOWNERS file over 3 MiB is not loaded ("CODEOWNERS files must be under 3 MB in size", GitHub docs, "CODEOWNERS file size").
