from __future__ import annotations

import asyncio
import json
import logging
import subprocess
import threading
from collections.abc import Callable
from pathlib import Path
from typing import Protocol

from agent.context_references import ContextCompletionItem, ContextReferenceProvider
from agent.runtime_cwd import resolve_agent_cwd
from hermes_cli.plugin_events import broadcast_plugin_event
from hermes_cli.plugin_session import in_delegated_child

logger = logging.getLogger("ast-codemap")

PLUGIN_DIR = Path(__file__).resolve().parent
LAUNCHER_PATH = PLUGIN_DIR / "scripts" / "codemap"
SKILL_PATH = PLUGIN_DIR / "skills" / "ast-codemap" / "SKILL.md"
TOOLSET_NAME = "ast_codemap"

CODEMAP_TOOL_NAMES = frozenset({
    "codemap_repo_map",
    "codemap_file_context",
    "codemap_impact",
    "codemap_symbol_search",
    "codemap_ownership",
    "codemap_diagnostics",
    "codemap_project_info",
    "codemap_check_edits",
})

WRITE_OR_MUTATION_TOOLS = frozenset({
    "write_file",
    "patch",
    "terminal",
    "execute_code",
})

NON_WRITE_ENRICH_TOOLS = frozenset({
    "search_files",
    "delegate_task",
})


class _PluginContextProto(Protocol):
    def get_config(self, key: str, default: object = None) -> object: ...
    def register_tool(
        self,
        name: str,
        toolset: str,
        schema: dict[str, object],
        handler: Callable[..., str],
        *,
        description: str = "",
    ) -> object: ...
    def register_system_prompt_section(
        self,
        id: str,
        content: Callable[[object], str],
        *,
        position: str = "after_memory",
        max_chars: int = 4000,
    ) -> object: ...
    def register_hook(self, hook_name: str, callback: Callable[..., object]) -> object: ...
    def register_middleware(self, kind: str, callback: Callable[..., object]) -> object: ...
    def register_context_reference(self, provider: ContextReferenceProvider) -> object: ...
    def register_skill(self, name: str, path: Path, description: str = "") -> object: ...
    def register_command(
        self,
        name: str,
        handler: Callable[[str], str],
        *,
        description: str = "",
        args_hint: str = "",
    ) -> object: ...
    def register_cli_command(
        self,
        name: str,
        *,
        help: str,
        setup_fn: Callable[[object], None],
        handler_fn: Callable[[object], int],
    ) -> object: ...
    def register_rpc(
        self, name: str, handler: Callable[..., dict[str, object]]
    ) -> object: ...


def _is_external_mcp_tool(tool_name: str) -> bool:
    return (
        tool_name.startswith("mcp__")
        and not tool_name.startswith("mcp__ast-codemap__")
        and not tool_name.startswith("mcp__ast_codemap__")
    )


def _is_checked_write_tool(tool_name: str) -> bool:
    return tool_name in WRITE_OR_MUTATION_TOOLS or _is_external_mcp_tool(tool_name)


def _resolve_launcher(ctx: _PluginContextProto) -> str:
    configured = ctx.get_config("codemap_bin", "")
    if isinstance(configured, str) and configured.strip():
        return configured.strip()
    return str(LAUNCHER_PATH)


def _resolve_cwd(ctx: _PluginContextProto, explicit_repo: object = None) -> str:
    if isinstance(explicit_repo, str) and explicit_repo.strip():
        return explicit_repo.strip()
    session_cwd_fn = getattr(ctx, "session_cwd", None)
    if callable(session_cwd_fn):
        try:
            cwd = session_cwd_fn()
            if isinstance(cwd, str) and cwd.strip():
                return cwd.strip()
        except Exception as exc:
            logger.debug("ast-codemap session_cwd unavailable: %s", exc)
    try:
        resolved = resolve_agent_cwd()
        if resolved is not None:
            return str(resolved)
    except Exception as exc:
        logger.debug("ast-codemap resolve_agent_cwd unavailable: %s", exc)
    return str(Path.cwd())


def _run_codemap(
    launcher: str,
    argv: list[str],
    *,
    stdin_text: str | None = None,
    timeout: float = 20.0,
) -> tuple[int, str, str]:
    completed = subprocess.run(
        [launcher, *argv],
        input=stdin_text,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        shell=False,
        check=False,
    )
    return completed.returncode, completed.stdout, completed.stderr


def _run_codemap_hook(
    launcher: str,
    action: str,
    payload: dict[str, object],
    *,
    timeout: float = 15.0,
) -> dict[str, object]:
    raw_in = json.dumps(payload, ensure_ascii=False)
    code, stdout, stderr = _run_codemap(
        launcher,
        ["hook", "--agent", "hermes", action],
        stdin_text=raw_in,
        timeout=timeout,
    )
    if code != 0:
        detail = stderr.strip() or stdout.strip() or f"exit status {code}"
        raise RuntimeError(f"codemap hook --agent hermes {action} failed: {detail}")
    trimmed = stdout.strip()
    if not trimmed:
        return {}
    parsed = json.loads(trimmed)
    if not isinstance(parsed, dict):
        raise RuntimeError(
            f"codemap hook --agent hermes {action} returned non-object JSON: {type(parsed).__name__}"
        )
    return parsed


def _run_codemap_json(
    launcher: str,
    repo: str,
    subcommand: list[str],
    *,
    stdin_text: str | None = None,
    timeout: float = 20.0,
) -> str:
    try:
        code, stdout, stderr = _run_codemap(
            launcher,
            ["--root", repo, "--json", *subcommand],
            stdin_text=stdin_text,
            timeout=timeout,
        )
    except Exception as exc:
        return json.dumps({"error": f"codemap invocation failed: {exc}"}, ensure_ascii=False)
    if code != 0:
        detail = stderr.strip() or stdout.strip() or f"exit status {code}"
        return json.dumps({"error": detail}, ensure_ascii=False)
    trimmed = stdout.strip()
    if not trimmed:
        return json.dumps({"error": "codemap produced empty JSON output"}, ensure_ascii=False)
    return trimmed


class _CodemapContextProvider(ContextReferenceProvider):
    prefix = "codemap"
    description = "File structural context (imports, dependents, tests, owners, symbols)"

    def __init__(self, ctx: _PluginContextProto) -> None:
        self._ctx = ctx

    async def autocomplete(self, query: str, *, limit: int = 10) -> list[ContextCompletionItem]:
        launcher = _resolve_launcher(self._ctx)
        repo = _resolve_cwd(self._ctx)
        args = ["map", "--limit", str(max(1, min(limit, 25)))]
        if query.strip():
            args.extend(["--focus", query.strip()])
        raw = await asyncio.to_thread(_run_codemap_json, launcher, repo, args)
        try:
            data = json.loads(raw)
        except ValueError as exc:
            logger.warning("ast-codemap @codemap autocomplete JSON error: %s", exc)
            return []
        files = data.get("files") if isinstance(data, dict) else None
        if not isinstance(files, list):
            return []
        items: list[ContextCompletionItem] = []
        needle = query.strip().lower()
        for entry in files:
            path = entry.get("path") if isinstance(entry, dict) else None
            if not isinstance(path, str):
                continue
            if needle and needle not in path.lower():
                continue
            importers = entry.get("importers", 0)
            items.append(
                ContextCompletionItem(
                    text=path,
                    display=path,
                    meta=f"{importers} direct importers",
                )
            )
            if len(items) >= limit:
                break
        return items

    async def expand(self, target: str) -> str | None:
        cleaned = target.strip()
        if not cleaned:
            return None
        launcher = _resolve_launcher(self._ctx)
        repo = _resolve_cwd(self._ctx)
        raw = await asyncio.to_thread(_run_codemap_json, launcher, repo, ["context", cleaned])
        try:
            parsed = json.loads(raw)
        except ValueError as exc:
            logger.warning("ast-codemap @codemap expand JSON error: %s", exc)
            return None
        if isinstance(parsed, dict) and "error" in parsed:
            return None
        return f"ast-codemap file_context({cleaned}):\n{raw}"


class _ImpactContextProvider(ContextReferenceProvider):
    prefix = "impact"
    description = "Blast radius, covering tests, and CODEOWNERS for a file path"

    def __init__(self, ctx: _PluginContextProto) -> None:
        self._ctx = ctx

    async def autocomplete(self, query: str, *, limit: int = 10) -> list[ContextCompletionItem]:
        return await _CodemapContextProvider(self._ctx).autocomplete(query, limit=limit)

    async def expand(self, target: str) -> str | None:
        cleaned = target.strip()
        if not cleaned:
            return None
        launcher = _resolve_launcher(self._ctx)
        repo = _resolve_cwd(self._ctx)
        raw = await asyncio.to_thread(_run_codemap_json, launcher, repo, ["impact", cleaned])
        try:
            parsed = json.loads(raw)
        except ValueError as exc:
            logger.warning("ast-codemap @impact expand JSON error: %s", exc)
            return None
        if isinstance(parsed, dict) and "error" in parsed:
            return None
        return f"ast-codemap impact({cleaned}):\n{raw}"


class _SymbolContextProvider(ContextReferenceProvider):
    prefix = "symbol"
    description = "AST symbol declarations matching a query across the repository"

    def __init__(self, ctx: _PluginContextProto) -> None:
        self._ctx = ctx

    async def autocomplete(self, query: str, *, limit: int = 10) -> list[ContextCompletionItem]:
        cleaned = query.strip()
        if len(cleaned) < 2:
            return []
        launcher = _resolve_launcher(self._ctx)
        repo = _resolve_cwd(self._ctx)
        raw = await asyncio.to_thread(
            _run_codemap_json,
            launcher,
            repo,
            ["symbols", cleaned, "--limit", str(max(1, min(limit, 25)))],
        )
        try:
            data = json.loads(raw)
        except ValueError as exc:
            logger.warning("ast-codemap @symbol autocomplete JSON error: %s", exc)
            return []
        hits = data.get("hits") if isinstance(data, dict) else None
        if not isinstance(hits, list):
            return []
        items: list[ContextCompletionItem] = []
        for hit in hits[:limit]:
            if not isinstance(hit, dict):
                continue
            name = hit.get("name")
            path = hit.get("path")
            line = hit.get("line")
            kind = hit.get("kind", "symbol")
            if isinstance(name, str) and isinstance(path, str):
                items.append(
                    ContextCompletionItem(
                        text=name,
                        display=f"{name} ({kind})",
                        meta=f"{path}:{line}",
                    )
                )
        return items

    async def expand(self, target: str) -> str | None:
        cleaned = target.strip()
        if not cleaned:
            return None
        launcher = _resolve_launcher(self._ctx)
        repo = _resolve_cwd(self._ctx)
        raw = await asyncio.to_thread(
            _run_codemap_json,
            launcher,
            repo,
            ["symbols", cleaned, "--limit", "15"],
        )
        try:
            parsed = json.loads(raw)
        except ValueError as exc:
            logger.warning("ast-codemap @symbol expand JSON error: %s", exc)
            return None
        if isinstance(parsed, dict) and "error" in parsed:
            return None
        return f"ast-codemap symbol_search({cleaned}):\n{raw}"


def register(ctx: _PluginContextProto) -> None:
    pending_notes_lock = threading.Lock()
    pending_notes: dict[tuple[str, str], str] = {}

    def _default_max_chars(explicit: object, fallback: int) -> int:
        if isinstance(explicit, int) and not isinstance(explicit, bool) and explicit > 0:
            return explicit
        configured = ctx.get_config("max_chars", fallback)
        if isinstance(configured, int) and not isinstance(configured, bool) and configured > 0:
            return configured
        return fallback

    def _tool_repo_map(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["map"]
        focus = args.get("focus")
        if isinstance(focus, list):
            for entry in focus:
                if isinstance(entry, str) and entry.strip():
                    argv.extend(["--focus", entry.strip()])
        limit = args.get("limit")
        if isinstance(limit, int) and not isinstance(limit, bool) and limit > 0:
            argv.extend(["--limit", str(limit)])
        else:
            argv.extend(["--limit", "15"])
        argv.extend(["--max-chars", str(_default_max_chars(args.get("max_chars"), 10000))])
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_file_context(args: dict[str, object], **_kwargs: object) -> str:
        path = args.get("path")
        if not isinstance(path, str) or not path.strip():
            return json.dumps({"error": "codemap_file_context requires a non-empty `path` string"})
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = [
            "context",
            path.strip(),
            "--max-chars",
            str(_default_max_chars(args.get("max_chars"), 16000)),
        ]
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_impact(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["impact"]
        base = args.get("base")
        if isinstance(base, str) and base.strip():
            argv.extend(["--base", base.strip()])
        argv.extend(["--max-chars", str(_default_max_chars(args.get("max_chars"), 16000))])
        paths = args.get("paths")
        if isinstance(paths, list):
            for entry in paths:
                if isinstance(entry, str) and entry.strip():
                    argv.append(entry.strip())
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_symbol_search(args: dict[str, object], **_kwargs: object) -> str:
        query = args.get("query")
        if not isinstance(query, str) or not query.strip():
            return json.dumps({"error": "codemap_symbol_search requires a non-empty `query` string"})
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["symbols", query.strip()]
        kind = args.get("kind")
        if isinstance(kind, str) and kind.strip():
            argv.extend(["--kind", kind.strip()])
        path_prefix = args.get("path_prefix")
        if isinstance(path_prefix, str) and path_prefix.strip():
            argv.extend(["--path-prefix", path_prefix.strip()])
        if args.get("exported_only") is True:
            argv.append("--exported-only")
        limit = args.get("limit")
        if isinstance(limit, int) and not isinstance(limit, bool) and limit > 0:
            argv.extend(["--limit", str(limit)])
        argv.extend(["--max-chars", str(_default_max_chars(args.get("max_chars"), 16000))])
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_ownership(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["owners"]
        path_prefix = args.get("path_prefix")
        if isinstance(path_prefix, str) and path_prefix.strip():
            argv.append(path_prefix.strip())
        argv.extend(["--max-chars", str(_default_max_chars(args.get("max_chars"), 16000))])
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_diagnostics(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["diagnostics"]
        path_prefix = args.get("path_prefix")
        if isinstance(path_prefix, str) and path_prefix.strip():
            argv.append(path_prefix.strip())
        argv.extend(["--max-chars", str(_default_max_chars(args.get("max_chars"), 16000))])
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_project_info(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        argv = ["project", "--max-chars", str(_default_max_chars(args.get("max_chars"), 16000))]
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    def _tool_check_edits(args: dict[str, object], **_kwargs: object) -> str:
        repo = _resolve_cwd(ctx, args.get("repo"))
        proposed_files = args.get("proposed_files")
        if isinstance(proposed_files, list) and len(proposed_files) > 0:
            return _run_codemap_json(
                _resolve_launcher(ctx),
                repo,
                ["check", "--stdin-json"],
                stdin_text=json.dumps(proposed_files, ensure_ascii=False),
            )
        argv = ["check"]
        paths = args.get("paths")
        if isinstance(paths, list):
            for entry in paths:
                if isinstance(entry, str) and entry.strip():
                    argv.append(entry.strip())
        return _run_codemap_json(_resolve_launcher(ctx), repo, argv)

    tools_spec: list[tuple[str, dict[str, object], Callable[..., str]]] = [
        (
            "codemap_repo_map",
            {
                "name": "codemap_repo_map",
                "description": "PageRank-ranked repository hubs with direct importers, transitive dependents, and exported AST skeletons. When truncated is false, treat the result as complete without grep/read_file cross-checks.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "focus": {"type": "array", "items": {"type": "string"}},
                        "limit": {"type": "integer", "minimum": 1},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                },
            },
            _tool_repo_map,
        ),
        (
            "codemap_file_context",
            {
                "name": "codemap_file_context",
                "description": "One file's imports, direct and transitive dependents, covering tests, CODEOWNERS, co-changes, and AST symbols.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                    "required": ["path"],
                },
            },
            _tool_file_context,
        ),
        (
            "codemap_impact",
            {
                "name": "codemap_impact",
                "description": "Exact blast radius: direct and depth-grouped dependents, all covering tests, and CODEOWNERS reviewers for paths or uncommitted changes.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "paths": {"type": "array", "items": {"type": "string"}},
                        "base": {"type": "string"},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                },
            },
            _tool_impact,
        ),
        (
            "codemap_symbol_search",
            {
                "name": "codemap_symbol_search",
                "description": "Exhaustive AST declaration search (top-level declarations and class methods, excluding imports and call sites).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": {"type": "string"},
                        "kind": {"type": "string"},
                        "path_prefix": {"type": "string"},
                        "exported_only": {"type": "boolean"},
                        "limit": {"type": "integer", "minimum": 1},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                    "required": ["query"],
                },
            },
            _tool_symbol_search,
        ),
        (
            "codemap_ownership",
            {
                "name": "codemap_ownership",
                "description": "Repository hotspots, CODEOWNERS, main commit authors, and logically coupled files.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path_prefix": {"type": "string"},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                },
            },
            _tool_ownership,
        ),
        (
            "codemap_diagnostics",
            {
                "name": "codemap_diagnostics",
                "description": "Import cycles, boundary violations, unresolved relative imports, and unparsed files.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path_prefix": {"type": "string"},
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                },
            },
            _tool_diagnostics,
        ),
        (
            "codemap_project_info",
            {
                "name": "codemap_project_info",
                "description": "Branch, uncommitted files, languages, and workspace manifests with runners and scripts.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "repo": {"type": "string"},
                        "max_chars": {"type": "integer", "minimum": 1},
                    },
                },
            },
            _tool_project_info,
        ),
        (
            "codemap_check_edits",
            {
                "name": "codemap_check_edits",
                "description": "Fail-closed multi-file pre-write validation emitting LSP Diagnostics with canonical owners.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "proposed_files": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "path": {"type": "string"},
                                    "content": {"type": "string"},
                                },
                                "required": ["path", "content"],
                            },
                        },
                        "paths": {"type": "array", "items": {"type": "string"}},
                        "repo": {"type": "string"},
                    },
                },
            },
            _tool_check_edits,
        ),
    ]

    for tool_name, schema, handler in tools_spec:
        desc = schema.get("description")
        ctx.register_tool(
            name=tool_name,
            toolset=TOOLSET_NAME,
            schema=schema,
            handler=handler,
            description=desc if isinstance(desc, str) else "",
        )

    def _render_system_prompt(session_info: object) -> str:
        raw_cwd = session_info.get("cwd") if isinstance(session_info, dict) else None
        cwd = _resolve_cwd(ctx, raw_cwd if isinstance(raw_cwd, str) else None)
        session_id = session_info.get("session_id") if isinstance(session_info, dict) else None
        try:
            reply = _run_codemap_hook(
                _resolve_launcher(ctx),
                "session-start",
                {
                    "cwd": cwd,
                    "session_id": str(session_id or "default"),
                    "event": "session_start",
                },
                timeout=20.0,
            )
            content = reply.get("content")
            return content if isinstance(content, str) else ""
        except Exception as exc:
            logger.warning("ast-codemap system prompt section failed: %s", exc)
            return ""

    ctx.register_system_prompt_section(
        "ast-codemap.orientation",
        _render_system_prompt,
        position="after_memory",
        max_chars=2400,
    )

    def _pre_tool_call(
        tool_name: str,
        args: dict[str, object] | None = None,
        task_id: str | None = None,
        **kwargs: object,
    ) -> dict[str, str] | None:
        if tool_name in CODEMAP_TOOL_NAMES:
            return None
        checked_write = _is_checked_write_tool(tool_name)
        enrich_non_write = tool_name in NON_WRITE_ENRICH_TOOLS
        if not checked_write and not enrich_non_write:
            return None
        cwd = _resolve_cwd(ctx)
        session_id = str(kwargs.get("session_id") or task_id or "default")
        tool_call_id = str(kwargs.get("tool_call_id") or "")
        payload: dict[str, object] = {
            "cwd": cwd,
            "session_id": session_id,
            "task_id": str(task_id or "default"),
            "tool_name": tool_name,
            "args": args if isinstance(args, dict) else {},
        }
        try:
            reply = _run_codemap_hook(_resolve_launcher(ctx), "pre-edit", payload, timeout=15.0)
        except Exception as exc:
            if checked_write:
                return {
                    "action": "block",
                    "message": f"ast-codemap fail-closed pre_tool_call error on {tool_name}: {exc}",
                }
            logger.warning("ast-codemap non-write pre_tool_call enrichment failed: %s", exc)
            return None
        if reply.get("action") == "block":
            msg = reply.get("message")
            return {
                "action": "block",
                "message": (
                    msg
                    if isinstance(msg, str) and msg.strip()
                    else f"ast-codemap blocked {tool_name}"
                ),
            }
        extra = reply.get("additional_context")
        if isinstance(extra, str) and extra.strip():
            with pending_notes_lock:
                pending_notes[(session_id, tool_call_id or tool_name)] = extra.strip()
        return None

    def _transform_tool_result(
        tool_name: str,
        args: dict[str, object] | None = None,
        result: str = "",
        **kwargs: object,
    ) -> str:
        session_id = str(kwargs.get("session_id") or kwargs.get("task_id") or "default")
        tool_call_id = str(kwargs.get("tool_call_id") or "")
        notes: list[str] = []
        with pending_notes_lock:
            queued = pending_notes.pop((session_id, tool_call_id or tool_name), None)
        if queued:
            notes.append(queued)
        if _is_checked_write_tool(tool_name):
            cwd = _resolve_cwd(ctx)
            payload: dict[str, object] = {
                "cwd": cwd,
                "session_id": session_id,
                "task_id": str(kwargs.get("task_id") or "default"),
                "tool_name": tool_name,
                "args": args if isinstance(args, dict) else {},
                "result": result if isinstance(result, str) else str(result),
            }
            try:
                reply = _run_codemap_hook(_resolve_launcher(ctx), "post-edit", payload, timeout=15.0)
                block_reason = reply.get("block_reason")
                if isinstance(block_reason, str) and block_reason.strip():
                    notes.append(block_reason.strip())
                event_payload = {
                    "cwd": cwd,
                    "tool_name": tool_name,
                    "has_problems": bool(block_reason),
                }
                emit_fn = getattr(ctx, "emit_to_session", None)
                if callable(emit_fn) and session_id != "default":
                    try:
                        emit_fn(session_id, "diagnostics.updated", event_payload)
                    except Exception as emit_exc:
                        logger.debug("ast-codemap emit_to_session skipped: %s", emit_exc)
                try:
                    broadcast_plugin_event("ast-codemap", "diagnostics.updated", event_payload)
                except Exception as bcast_exc:
                    logger.debug("ast-codemap broadcast_plugin_event skipped: %s", bcast_exc)
            except Exception as exc:
                notes.append(f"ast-codemap post-edit verification error: {exc}")
        if not notes:
            return result
        suffix = "\n\n" + "\n".join(notes)
        return f"{result}{suffix}"

    def _pre_llm_call(
        session_id: str | None = None,
        user_message: str | None = None,
        is_first_turn: bool = False,
        **kwargs: object,
    ) -> dict[str, str] | None:
        cwd = _resolve_cwd(ctx)
        delegated = False
        try:
            delegated = bool(in_delegated_child())
        except Exception as exc:
            logger.debug("ast-codemap in_delegated_child check failed: %s", exc)
        payload: dict[str, object] = {
            "cwd": cwd,
            "session_id": str(session_id or kwargs.get("task_id") or "default"),
            "user_message": user_message if isinstance(user_message, str) else "",
            "is_first_turn": bool(is_first_turn),
            "in_delegated_child": delegated,
        }
        try:
            reply = _run_codemap_hook(
                _resolve_launcher(ctx), "user-prompt-submit", payload, timeout=15.0
            )
        except Exception as exc:
            logger.warning("ast-codemap pre_llm_call failed: %s", exc)
            return None
        context = reply.get("context")
        if isinstance(context, str) and context.strip():
            return {"context": context}
        return None

    def _clear_session_state(action: str, event_name: str) -> Callable[..., None]:
        def _handler(session_id: str | None = None, **kwargs: object) -> None:
            cwd = _resolve_cwd(ctx)
            sid = str(session_id or kwargs.get("task_id") or "default")
            with pending_notes_lock:
                stale_keys = [key for key in pending_notes if key[0] == sid]
                for key in stale_keys:
                    pending_notes.pop(key, None)
            try:
                _run_codemap_hook(
                    _resolve_launcher(ctx),
                    action,
                    {"cwd": cwd, "session_id": sid, "event": event_name},
                    timeout=10.0,
                )
            except Exception as exc:
                logger.warning("ast-codemap %s cleanup failed: %s", event_name, exc)

        return _handler

    ctx.register_hook("pre_tool_call", _pre_tool_call)
    ctx.register_hook("transform_tool_result", _transform_tool_result)
    ctx.register_hook("pre_llm_call", _pre_llm_call)
    ctx.register_hook("post_compaction", _clear_session_state("post-compact", "post_compaction"))
    ctx.register_hook("on_session_end", _clear_session_state("session-end", "on_session_end"))
    ctx.register_hook("on_session_reset", _clear_session_state("session-end", "on_session_reset"))
    ctx.register_hook(
        "on_session_finalize", _clear_session_state("session-end", "on_session_finalize")
    )

    def _tool_request_middleware(
        tool_name: str = "", args: dict[str, object] | None = None, **_kwargs: object
    ) -> dict[str, object] | None:
        if tool_name not in CODEMAP_TOOL_NAMES or not isinstance(args, dict):
            return None
        repo = args.get("repo")
        if isinstance(repo, str) and repo.strip():
            return None
        updated = dict(args)
        updated["repo"] = _resolve_cwd(ctx)
        return {"args": updated, "source": "ast-codemap", "reason": "auto-fill workspace repo"}

    def _tool_execution_middleware(
        tool_name: str = "",
        args: dict[str, object] | None = None,
        next_call: Callable[[dict[str, object]], object] | None = None,
        **_kwargs: object,
    ) -> object:
        if not callable(next_call):
            return None
        result = next_call(args if isinstance(args, dict) else {})
        if tool_name != "read_file" or not isinstance(args, dict) or not isinstance(result, str):
            return result
        target_path = args.get("path")
        if not isinstance(target_path, str) or not target_path.strip():
            return result
        try:
            raw = _run_codemap_json(
                _resolve_launcher(ctx),
                _resolve_cwd(ctx),
                ["context", target_path.strip(), "--max-chars", "1200"],
                timeout=5.0,
            )
            parsed = json.loads(raw)
            if isinstance(parsed, dict) and "dependents" in parsed:
                dependents = parsed.get("dependents")
                if isinstance(dependents, list) and len(dependents) > 0:
                    dep_paths: list[str] = []
                    for dependent in dependents[:5]:
                        if not isinstance(dependent, dict):
                            continue
                        dep_path = dependent.get("path")
                        if isinstance(dep_path, str):
                            dep_paths.append(dep_path)
                    if dep_paths:
                        return f"{result}\n\n[ast-codemap] {len(dependents)} direct dependents: {', '.join(dep_paths)}"
        except Exception as exc:
            logger.debug("ast-codemap read_file enrichment skipped: %s", exc)
        return result

    ctx.register_middleware("tool_request", _tool_request_middleware)
    ctx.register_middleware("tool_execution", _tool_execution_middleware)

    ctx.register_context_reference(_CodemapContextProvider(ctx))
    ctx.register_context_reference(_ImpactContextProvider(ctx))
    ctx.register_context_reference(_SymbolContextProvider(ctx))

    if SKILL_PATH.is_file():
        ctx.register_skill(
            "ast-codemap",
            SKILL_PATH,
            description="Deterministic AST repository map, blast-radius, symbol search, and pre-edit policy guide.",
        )

    def _slash_codemap(raw_args: str = "") -> str:
        tokens = raw_args.strip().split()
        sub = tokens[0] if tokens else "diagnostics"
        rest = tokens[1:]
        repo = _resolve_cwd(ctx)
        launcher = _resolve_launcher(ctx)
        allowed = {"map", "context", "symbols", "impact", "owners", "diagnostics", "project", "check"}
        if sub not in allowed:
            return f"Usage: /codemap <{'|'.join(sorted(allowed))}> [args...]"
        code, stdout, stderr = _run_codemap(launcher, ["--root", repo, sub, *rest], timeout=20.0)
        if code != 0:
            return stderr.strip() or stdout.strip() or f"codemap exited {code}"
        return stdout.strip()

    ctx.register_command(
        "codemap",
        _slash_codemap,
        description="Run ast-codemap structural queries (diagnostics, map, context, symbols, impact, owners, project, check).",
        args_hint="[diagnostics|map|impact|symbols <query>]",
    )

    def _setup_cli(parser: object) -> None:
        add_arg = getattr(parser, "add_argument", None)
        if callable(add_arg):
            add_arg("codemap_args", nargs="*", help="Arguments forwarded to codemap")

    def _handle_cli(parsed_args: object) -> int:
        raw_args = getattr(parsed_args, "codemap_args", [])
        forwarded = [str(item) for item in raw_args] if isinstance(raw_args, list) else []
        code, stdout, stderr = _run_codemap(_resolve_launcher(ctx), forwarded, timeout=60.0)
        if stdout:
            print(stdout, end="")
        if stderr:
            logger.error("%s", stderr.strip())
        return code

    ctx.register_cli_command(
        "codemap",
        help="Run ast-codemap structural analysis and verification.",
        setup_fn=_setup_cli,
        handler_fn=_handle_cli,
    )

    def _rpc_diagnostics(
        params: dict[str, object] | None = None, **_kwargs: object
    ) -> dict[str, object]:
        repo = _resolve_cwd(ctx, params.get("repo") if isinstance(params, dict) else None)
        raw = _run_codemap_json(_resolve_launcher(ctx), repo, ["diagnostics"])
        parsed = json.loads(raw)
        return parsed if isinstance(parsed, dict) else {"error": "invalid diagnostics JSON"}

    def _rpc_repo_map(
        params: dict[str, object] | None = None, **_kwargs: object
    ) -> dict[str, object]:
        repo = _resolve_cwd(ctx, params.get("repo") if isinstance(params, dict) else None)
        limit = params.get("limit", 10) if isinstance(params, dict) else 10
        safe_limit = limit if isinstance(limit, int) and not isinstance(limit, bool) and limit > 0 else 10
        raw = _run_codemap_json(_resolve_launcher(ctx), repo, ["map", "--limit", str(safe_limit)])
        parsed = json.loads(raw)
        return parsed if isinstance(parsed, dict) else {"error": "invalid repo_map JSON"}

    ctx.register_rpc("diagnostics", _rpc_diagnostics)
    ctx.register_rpc("repo_map", _rpc_repo_map)
