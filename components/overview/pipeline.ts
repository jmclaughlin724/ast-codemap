import { MILLISECONDS, PERCENT, quotient } from "../shared/format.ts";
import { microMedianMs } from "../shared/measurements.ts";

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
  const firstSync = microMedianMs("index/first_sync");
  const resync = microMedianMs("index/resync_unchanged");
  const postEdit = microMedianMs("hooks/post_edit_unchanged");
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
      stages: "1 2 3 6",
      connectors: "1 2",
      statSkip: "verify sources",
      query: `Ready in ${MILLISECONDS.format(resync)}`,
      latency: MILLISECONDS.format(resync),
      barWidth: share(resync),
      description:
        "Matching source hashes and extractor identity skip parsing. Timings are historical, before content verification.",
    },
    {
      id: "edit",
      tab: `1-File Hook · ${MILLISECONDS.format(postEdit)}`,
      stages: "1 2 3 6",
      connectors: "1 2",
      statSkip: "verify sources",
      query: `blake3 match · ${MILLISECONDS.format(postEdit)}`,
      latency: MILLISECONDS.format(postEdit),
      barWidth: share(postEdit),
      description:
        "The post-edit hook checks the work tree and reconciles pending findings. Matching source hashes avoid re-parsing. Timings are historical.",
    },
  ];
}
