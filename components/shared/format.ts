export const COUNT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });

export const BYTES = new Intl.NumberFormat("en-US", {
  notation: "compact",
  style: "unit",
  unit: "byte",
  unitDisplay: "narrow",
  maximumFractionDigits: 1,
});

export const TOKEN_COUNT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});

export const MILLISECONDS = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "millisecond",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

export const SECONDS = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "second",
  unitDisplay: "narrow",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

export const PERCENT = new Intl.NumberFormat("en-US", {
  style: "unit",
  unit: "percent",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

export const SHARE = new Intl.NumberFormat("en-US", {
  style: "percent",
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

export const MULTIPLE = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 1,
  maximumFractionDigits: 1,
});

export const DOLLARS = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });

export function barPercent(share: number, minimum: number): number {
  return share === 0 ? 0 : Math.max(minimum, share);
}

export function quotient(numerator: number, denominator: number, what: string): number {
  if (denominator === 0) {
    throw new Error(`${what}: cannot divide ${String(numerator)} by 0`);
  }
  return numerator / denominator;
}

export function change(reductionPct: number): string {
  return reductionPct < 0
    ? `+${PERCENT.format(-reductionPct)}`
    : `−${PERCENT.format(reductionPct)}`;
}
