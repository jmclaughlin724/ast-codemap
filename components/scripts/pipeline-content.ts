import { microMedianMs } from "../../scripts/measurement-lookups.ts";
import { MILLISECONDS, PERCENT, quotient } from "./format.ts";
import { widgets } from "./measurements.ts";

export interface SyncMode {
  id: string;
  tab: string;
  stages: string;
  connectors: string;
  statSkip: string;
  query: string;
  latency: string;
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
      tab: `1-File Hook · ${MILLISECONDS.format(postEdit)}`,
      stages: "3 6",
      connectors: "",
      statSkip: "no tree walk",
      query: `blake3 match · ${MILLISECONDS.format(postEdit)}`,
      latency: MILLISECONDS.format(postEdit),
      barWidth: share(postEdit),
      description:
        "The post-edit hook skips the tree walk and hashes only the edited file with blake3; when content is unchanged it short-circuits AST parsing and edge resolution before checking SQLite diagnostics.",
    },
  ];
}
