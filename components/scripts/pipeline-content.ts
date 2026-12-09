/**
 * The text `VisualPipelineChart.astro` renders for its three sync modes. The copy and the stage
 * lists live here; each latency is a Criterion median from `visual-widgets.json`.
 */

import { microMedianMs } from "../../scripts/measurement-lookups.ts";
import { formatMs, quotient, roundToTenth } from "./format.ts";
import { widgets } from "./measurements.ts";

export interface SyncMode {
  id: string;
  tab: string;
  /** Numbers of the diagram stages that run in this mode, space-separated. */
  stages: string;
  /** Numbers of the diagram connectors that carry work in this mode, space-separated. */
  connectors: string;
  statSkip: string;
  query: string;
  latency: string;
  /** CSS width of the latency bar: this mode's median as a share of the cold sync. */
  barWidth: string;
  description: string;
}

const ALL_STAGES = "1 2 3 4 5 6";
const ALL_CONNECTORS = "1 2 3 4 5";

export function syncModes(): SyncMode[] {
  const firstSync = microMedianMs(widgets, "index/first_sync");
  const resync = microMedianMs(widgets, "index/resync_unchanged");
  const postEdit = microMedianMs(widgets, "hooks/post_edit_unchanged");
  const share = (ms: number): string =>
    `${String(roundToTenth(quotient(ms, firstSync, "index/first_sync median") * 100))}%`;
  return [
    {
      id: "cold",
      tab: `Cold · ${formatMs(firstSync, 1)}`,
      stages: ALL_STAGES,
      connectors: ALL_CONNECTORS,
      statSkip: "0 skipped",
      query: `Ready in ${formatMs(firstSync, 0)}`,
      latency: formatMs(firstSync, 1),
      barWidth: share(firstSync),
      description: "Cold full AST + SQLite WAL index.",
    },
    {
      id: "warm",
      tab: `Unchanged · ${formatMs(resync, 1)}`,
      stages: "1 2 6",
      connectors: "1",
      statSkip: "unchanged skipped",
      query: `Ready in ${formatMs(resync, 1)}`,
      latency: formatMs(resync, 1),
      barWidth: share(resync),
      description: "Unchanged files short-circuit at Stage 2 with zero parsing.",
    },
    {
      id: "edit",
      tab: `1-File Edit · ${formatMs(postEdit, 1)}`,
      stages: ALL_STAGES,
      connectors: ALL_CONNECTORS,
      statSkip: "1 file parsed",
      query: `1 file updated · ${formatMs(postEdit, 1)}`,
      latency: formatMs(postEdit, 1),
      barWidth: share(postEdit),
      description:
        "Only the 1 modified file hashes, parses, re-links edges, and commits atomically.",
    },
  ];
}
