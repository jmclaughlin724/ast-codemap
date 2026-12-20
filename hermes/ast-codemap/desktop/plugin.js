import {
  PALETTE_AREA,
  PANES_AREA,
  STATUSBAR_AREAS,
  host,
  queryClient,
  useQuery,
  useValue,
} from "@hermes/plugin-sdk";
import { jsx, jsxs } from "react/jsx-runtime";

function CodemapPane() {
  const cwd = useValue(host.state.cwd);
  const repo = typeof cwd === "string" ? cwd : "";

  const diagQuery = useQuery({
    queryKey: ["ast-codemap", "diagnostics", repo],
    enabled: repo.length > 0,
    queryFn: () => host.request("plugin.ast-codemap.diagnostics", { repo }),
  });

  const mapQuery = useQuery({
    queryKey: ["ast-codemap", "repo_map", repo],
    enabled: repo.length > 0,
    queryFn: () => host.request("plugin.ast-codemap.repo_map", { repo, limit: 8 }),
  });

  const diag = diagQuery.data;
  const totals = diag?.totals;
  const cycles = totals?.import_cycles ?? "—";
  const boundaries = totals?.boundary_violations ?? "—";
  const unresolved = totals?.unresolved_imports ?? "—";
  const unparsed = totals?.unparsed_files ?? "—";
  const files = mapQuery.data && Array.isArray(mapQuery.data.files) ? mapQuery.data.files : [];

  return jsxs("div", {
    className: "flex h-full flex-col gap-3 overflow-auto p-3 text-xs",
    style: { color: "var(--ui-text-secondary)" },
    children: [
      jsxs("div", {
        className: "flex items-center justify-between border-b pb-2",
        style: { borderColor: "var(--ui-stroke-secondary)" },
        children: [
          jsx("span", { className: "font-medium", children: "ast-codemap" }),
          jsx("button", {
            type: "button",
            className: "rounded px-2 py-0.5 text-[0.6875rem]",
            style: { color: "var(--ui-accent)" },
            onClick: () => {
              void queryClient.invalidateQueries({ queryKey: ["ast-codemap"] });
            },
            children: "Refresh",
          }),
        ],
      }),
      diag?.coverage_complete === true
        ? null
        : jsx("div", {
            children:
              (diag?.error ?? diag?.index_notes?.join(" ")) ||
              "Index coverage incomplete or unavailable",
          }),
      jsxs("div", {
        className: "grid grid-cols-2 gap-1.5",
        children: [
          jsx("div", { children: `Cycles: ${String(cycles)}` }),
          jsx("div", { children: `Boundaries: ${String(boundaries)}` }),
          jsx("div", { children: `Unresolved: ${String(unresolved)}` }),
          jsx("div", { children: `Unparsed: ${String(unparsed)}` }),
        ],
      }),
      jsxs("div", {
        className: "flex flex-col gap-1",
        children: [
          jsx("div", {
            className: "font-medium",
            style: { color: "var(--ui-text-tertiary)" },
            children: "Top Ranked Hubs",
          }),
          files.length === 0
            ? jsx("div", {
                style: { color: "var(--ui-text-quaternary)" },
                children: mapQuery.isLoading
                  ? "Indexing repository..."
                  : (mapQuery.data?.error ??
                    (mapQuery.data?.coverage_complete === true && mapQuery.data?.truncated === false
                      ? "No indexed hubs"
                      : "Hub results incomplete or unavailable")),
              })
            : files.map((file) =>
                jsxs(
                  "div",
                  {
                    className: "flex items-center justify-between gap-2 truncate",
                    children: [
                      jsx("span", { className: "truncate", children: String(file.path) }),
                      jsx("span", {
                        style: { color: "var(--ui-text-tertiary)" },
                        children: `${String(file.importers)} imp`,
                      }),
                    ],
                  },
                  String(file.path),
                ),
              ),
        ],
      }),
    ],
  });
}

function CodemapStatusChip() {
  const cwd = useValue(host.state.cwd);
  const repo = typeof cwd === "string" ? cwd : "";

  const diagQuery = useQuery({
    queryKey: ["ast-codemap", "diagnostics", repo],
    enabled: repo.length > 0,
    queryFn: () => host.request("plugin.ast-codemap.diagnostics", { repo }),
  });

  const diag = diagQuery.data;
  const counts = Object.values(diag?.totals ?? {});
  const complete =
    diagQuery.isSuccess &&
    diag?.coverage_complete === true &&
    counts.length > 0 &&
    counts.every((n) => Number.isSafeInteger(n) && n >= 0);
  const total = counts.reduce((sum, n) => sum + n, 0);

  return jsx("button", {
    type: "button",
    className: "px-1.5 text-[0.6875rem]",
    style: { color: !complete || total > 0 ? "var(--ui-accent)" : "var(--ui-text-tertiary)" },
    onClick: () => {
      void queryClient.invalidateQueries({ queryKey: ["ast-codemap"] });
    },
    children: !complete
      ? "codemap: incomplete"
      : total > 0
        ? `codemap: ${String(total)} issues`
        : "codemap: ok",
  });
}

export default {
  id: "ast-codemap",
  name: "ast-codemap",
  defaultEnabled: false,
  register(ctx) {
    ctx.register({
      id: "architecture-pane",
      area: PANES_AREA,
      title: "ast-codemap",
      data: { placement: "right", width: "300px" },
      render: () => jsx(CodemapPane, {}),
    });
    ctx.register({
      id: "diagnostics-chip",
      area: STATUSBAR_AREAS.right,
      order: 125,
      render: () => jsx(CodemapStatusChip, {}),
    });
    ctx.register({
      id: "refresh-diagnostics",
      area: PALETTE_AREA,
      data: {
        id: "ast-codemap.refresh",
        label: "ast-codemap: Refresh AST Diagnostics & Hubs",
        keywords: ["codemap", "ast", "diagnostics", "architecture"],
        run: () => {
          void queryClient.invalidateQueries({ queryKey: ["ast-codemap"] });
        },
      },
    });
    ctx.onEvent("plugin.ast-codemap.diagnostics.updated", () => {
      void queryClient.invalidateQueries({ queryKey: ["ast-codemap"] });
    });
  },
};
