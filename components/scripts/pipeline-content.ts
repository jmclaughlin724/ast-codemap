/**
 * The text `VisualPipelineChart.astro` renders for its three sync modes. The copy and the stage
 * lists live here; each latency is a Criterion median from `visual-widgets.json`.
 */

import { microMedianMs } from "../../scripts/measurement-lookups.ts";
import { MILLISECONDS, PERCENT, quotient } from "./format.ts";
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
    PERCENT.format(quotient(ms, firstSync, "index/first_sync median") * 100);
  const wholeMs = new Intl.NumberFormat("en-US", {
    style: "unit",
    unit: "millisecond",
    maximumFractionDigits: 0,
  });
  return [
    {
      id: "cold",
      tab: `Cold · ${MILLISECONDS.format(firstSync)}`,
      stages: ALL_STAGES,
      connectors: ALL_CONNECTORS,
      statSkip: "0 skipped",
      query: `Ready in ${wholeMs.format(firstSync)}`,
      latency: MILLISECONDS.format(firstSync),
      barWidth: share(firstSync),
      description: "Cold full AST + SQLite WAL index.",
    },
    {
      id: "warm",
      tab: `Unchanged · ${MILLISECONDS.format(resync)}`,
      stages: "1 2 6",
      connectors: "1",
      statSkip: "unchanged skipped",
      query: `Ready in ${MILLISECONDS.format(resync)}`,
      latency: MILLISECONDS.format(resync),
      barWidth: share(resync),
      description: "Unchanged files short-circuit at Stage 2 with zero parsing.",
    },
    {
      id: "edit",
      tab: `1-File Edit · ${MILLISECONDS.format(postEdit)}`,
      // `inventory::sync_file` neither walks the tree nor stats other files.
      stages: "3 4 5 6",
      connectors: "3 4 5",
      statSkip: "no tree walk",
      query: `1 file updated · ${MILLISECONDS.format(postEdit)}`,
      latency: MILLISECONDS.format(postEdit),
      barWidth: share(postEdit),
      description:
        "The post-edit hook hashes, parses and re-links only the edited file; the median is the whole hook process for an edit that left the file's content unchanged.",
    },
  ];
}
