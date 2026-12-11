/**
 * The colors and shared building blocks of the generated images (OG cards, marketing assets and
 * repository receipts), so each generator holds no copy of them.
 */

import type { ContainerNode } from "takumi-js";
import { container, image, text } from "takumi-js/helpers";
import { barPercent } from "../components/scripts/format.ts";
import { DISPLAY } from "./generated-inputs.mts";

export const PALETTE = {
  bg: "#0E0E0D",
  card: "#151513",
  cardInset: "#1B1B18",
  border: "#2A2925",
  borderSoft: "#22211E",
  ink: "#F2F1EC",
  muted: "#B4B2AA",
  dim: "#828078",
  barTrack: "#242320",
  barDef: "#6E6C65",
  brand: "#F26A1B",
  brandBright: "#FF8A47",
  brandTint: "rgba(242, 106, 27, 0.16)",
  brandBorder: "rgba(242, 106, 27, 0.45)",
  terminal: "#0A0A09",
  green: "#34B374",
  greenTint: "rgba(52, 179, 116, 0.15)",
  greenBorder: "rgba(52, 179, 116, 0.45)",
  amber: "#E2A632",
  amberTint: "rgba(226, 166, 50, 0.15)",
  amberBorder: "rgba(226, 166, 50, 0.45)",
  red: "#E56350",
  redTint: "rgba(229, 99, 80, 0.15)",
  redBorder: "rgba(229, 99, 80, 0.45)",
  blue: "#74B0FF",
  blueTint: "rgba(116, 176, 255, 0.15)",
  blueBorder: "rgba(116, 176, 255, 0.45)",
};

/** Pixel sizes of one agent logo row. */
export interface LogoRowDims {
  tile: number;
  icon: number;
  gap: number;
  radius: number;
}

/** A row of square logo tiles, one per icon, in the order given. */
export function agentLogoRow(icons: Uint8Array[], dims: LogoRowDims): ContainerNode {
  return container({
    style: {
      display: "flex",
      flexDirection: "row",
      flexWrap: "nowrap",
      gap: dims.gap,
      justifyContent: "center",
      alignItems: "center",
    },
    children: icons.map((src) =>
      container({
        style: {
          width: dims.tile,
          height: dims.tile,
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: PALETTE.card,
          border: `1.5px solid ${PALETTE.border}`,
          borderRadius: dims.radius,
        },
        children: [image({ src, width: dims.icon, height: dims.icon })],
      }),
    ),
  });
}

/** Pixel sizes of one logo-and-label mark. */
export interface MarkDims {
  logo: number;
  font: number;
  gap: number;
}

/** A logo beside a label in the display face: the header of every generated image. */
export function brandMark(logo: Uint8Array, label: string, dims: MarkDims): ContainerNode {
  return container({
    style: { display: "flex", alignItems: "center", gap: dims.gap },
    children: [
      image({ src: logo, width: dims.logo, height: dims.logo }),
      text(label, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: dims.font,
        fontWeight: 700,
        letterSpacing: "-0.03em",
      }),
    ],
  });
}

/**
 * A horizontal bar filled to `pct` percent: a measured 0% draws no fill, and any other value at
 * least a 3% sliver, so a small value stays visible (`barPercent`).
 */
export function bar(pct: number, color: string, height: number): ContainerNode {
  return container({
    style: {
      display: "flex",
      width: "100%",
      height,
      borderRadius: 999,
      backgroundColor: PALETTE.barTrack,
      overflow: "hidden",
    },
    children: [
      container({
        style: {
          width: `${Math.min(100, barPercent(pct, 3))}%`,
          height,
          borderRadius: 999,
          backgroundColor: color,
        },
      }),
    ],
  });
}
