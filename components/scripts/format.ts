/**
 * The number formats the site components and the image generators share, one
 * `Intl.NumberFormat` per format, the division that refuses a zero denominator, and the sign of a
 * stored reduction.
 */

/** A whole number with digit grouping: `4,584`. Also renders a ratio rounded to a whole number. */
export const COUNT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

/** A byte size in B, KB or MB: `512B`, `9.4KB`, `1.7MB`. */
export const BYTES = new Intl.NumberFormat("en-US", {
  notation: "compact",
  style: "unit",
  unit: "byte",
  unitDisplay: "narrow",
  maximumFractionDigits: 1,
});

/** A token count without its unit: `455`, `19.9K`, `1.2M`. */
export const TOKEN_COUNT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

/** A latency to one decimal: `36.3 ms`. */
export const MILLISECONDS = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "millisecond",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

/** A wall time to one decimal: `860.3s`. The caller converts milliseconds to seconds. */
export const SECONDS = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "second",
  unitDisplay: "narrow",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

/** A value already in percent, to one decimal: `46.6%`. Also a CSS width. */
export const PERCENT = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "percent",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

/**
 * A fraction as a percent to one decimal: a recall of `0.93125` reads `93.1%`, `1` reads `100.0%`.
 * Also a CSS width.
 */
export const SHARE = new Intl.NumberFormat("en-US", {
  style: "percent",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

/** A ratio to one decimal; the caller appends `×`: `11.8`. */
export const MULTIPLE = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

/** An amount in US dollars to the cent: `$0.42`. */
export const DOLLARS = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });

/**
 * The length, in percent of the scale, of the bar for a value at `share` percent: a measured zero
 * draws no bar, and any other value at least `minimum` percent, so a small value stays visible.
 */
export function barPercent(share: number, minimum: number): number {
  return share === 0 ? 0 : Math.max(minimum, share);
}

/** `numerator / denominator`; a zero denominator is a data error, not a value to render. */
export function quotient(numerator: number, denominator: number, what: string): number {
  if (denominator === 0) {
    throw new Error(`${what}: cannot divide ${String(numerator)} by 0`);
  }
  return numerator / denominator;
}

/**
 * A stored reduction in percent as the change it describes: `53.3` reads `−53.3%`, `-12.5` reads
 * `+12.5%`. The minus is U+2212, which no `Intl.NumberFormat` option writes for `en-US`.
 */
export function change(reductionPct: number): string {
  return reductionPct < 0
    ? `+${PERCENT.format(-reductionPct)}`
    : `−${PERCENT.format(reductionPct)}`;
}
