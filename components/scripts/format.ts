/** Number and path formatting the three visual components share. */

export function formatBytes(bytes: number): string {
  if (bytes < 1000) return `${String(Math.round(bytes))} B`;
  if (bytes < 1_000_000) return `${(bytes / 1000).toFixed(1)} KB`;
  return `${(bytes / 1_000_000).toFixed(2)} MB`;
}

/** A token count without its unit: `455`, `19.9k`, `1.20M`. */
export function formatTokenCount(tokens: number): string {
  if (tokens < 1000) return String(Math.round(tokens));
  if (tokens < 1_000_000) return `${(tokens / 1000).toFixed(1)}k`;
  return `${(tokens / 1_000_000).toFixed(2)}M`;
}

export function formatTokens(tokens: number): string {
  return `${formatTokenCount(tokens)} tok`;
}

export function formatMultiple(ratio: number): string {
  return ratio >= 20 ? `${String(Math.round(ratio))}×` : `${ratio.toFixed(1)}×`;
}

export function formatSeconds(ms: number): string {
  const seconds = ms / 1000;
  return seconds >= 100 ? `${String(Math.round(seconds))}s` : `${seconds.toFixed(1)}s`;
}

export function formatMs(ms: number, digits: number): string {
  return `${ms.toFixed(digits)} ms`;
}

export function roundToTenth(value: number): number {
  return Math.round(value * 10) / 10;
}

/** `numerator / denominator`; a zero denominator is a data error, not a value to render. */
export function quotient(numerator: number, denominator: number, what: string): number {
  if (denominator === 0) {
    throw new Error(`${what}: cannot divide ${String(numerator)} by 0`);
  }
  return numerator / denominator;
}

/** The last segment of a `/`-separated repository path. */
export function fileName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}
