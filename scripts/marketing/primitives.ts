import type { ContainerNode, Node } from "takumi-js";
import { container, image, text } from "takumi-js/helpers";
import { DISPLAY, MONO } from "../generated-inputs.mts";
import { PALETTE, agentLogoRow, bar, brandMark } from "../image-theme.ts";
import type { LogoRowDims, MarkDims } from "../image-theme.ts";
import { ICONS, LINKS, LOGO_ICONS, LOGO_LG, LOGO_MD } from "./data.ts";
import type { AgentFigures } from "./data.ts";

export function pill(
  label: string,
  {
    color = PALETTE.brandBright,
    bg = PALETTE.brandTint,
    border = PALETTE.brandBorder,
    fontSize = 20,
    padX = 16,
    padY = 7,
  }: {
    color?: string;
    bg?: string;
    border?: string;
    fontSize?: number;
    padX?: number;
    padY?: number;
  } = {},
): ContainerNode {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      backgroundColor: bg,
      border: `1.5px solid ${border}`,
      borderRadius: 999,
      paddingLeft: padX,
      paddingRight: padX,
      paddingTop: padY,
      paddingBottom: padY,
    },
    children: [
      text(label, {
        color,
        fontFamily: MONO,
        fontSize,
        fontWeight: 600,
      }),
    ],
  });
}

export function cardHeader(
  title: string,
  { titleSize = 54, compactLogo = false }: { titleSize?: number; compactLogo?: boolean } = {},
): ContainerNode {
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 24,
    },
    children: [
      text(title, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: titleSize,
        fontWeight: 700,
        letterSpacing: "-0.035em",
        lineHeight: 1.05,
        flex: 1,
      }),
      compactLogo
        ? image({ src: ICONS.logo, width: 44, height: 44 })
        : brandMark(ICONS.logo, LINKS.name, { logo: 40, font: 30, gap: 10 }),
    ],
  });
}

export function cardFooter(
  left: string | Node | null,
  rightText: string,
  fontSize = 20,
): ContainerNode {
  const children: Node[] = [];
  if (typeof left === "string") {
    children.push(
      text(left, {
        color: PALETTE.muted,
        fontFamily: MONO,
        fontSize,
        fontWeight: 500,
      }),
    );
  } else if (left !== null) {
    children.push(left);
  }
  children.push(
    text(rightText, {
      color: PALETTE.brandBright,
      fontFamily: MONO,
      fontSize,
      fontWeight: 600,
      flexShrink: 0,
    }),
  );
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: left === null ? "flex-end" : "space-between",
      paddingTop: 14,
      borderTop: `1.5px solid ${PALETTE.border}`,
    },
    children,
  });
}

export function windowDots(
  title: string,
  rightBadge: Node | null = null,
  titleSize = 20,
): ContainerNode {
  const children: Node[] = [
    container({
      style: { display: "flex", alignItems: "center", gap: 16 },
      children: [
        container({
          style: { display: "flex", alignItems: "center", gap: 9 },
          children: [
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E56350" },
            }),
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#E2A632" },
            }),
            container({
              style: { width: 14, height: 14, borderRadius: 999, backgroundColor: "#34B374" },
            }),
          ],
        }),
        text(title, { color: PALETTE.ink, fontFamily: MONO, fontSize: titleSize, fontWeight: 600 }),
      ],
    }),
  ];
  if (rightBadge) {
    children.push(rightBadge);
  }
  return container({
    style: {
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      paddingLeft: 24,
      paddingRight: 24,
      paddingTop: 15,
      paddingBottom: 15,
      backgroundColor: PALETTE.card,
      borderBottom: `1.5px solid ${PALETTE.border}`,
    },
    children,
  });
}

export const stepBox = (
  label: string,
  sub: string,
  {
    border = PALETTE.border,
    bg = PALETTE.cardInset,
    accent = PALETTE.ink,
  }: { border?: string; bg?: string; accent?: string } = {},
): ContainerNode =>
  container({
    style: {
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      gap: 8,
      backgroundColor: bg,
      border: `2px solid ${border}`,
      borderRadius: 16,
      paddingLeft: 24,
      paddingRight: 24,
      paddingTop: 20,
      paddingBottom: 20,
      flex: 1,
    },
    children: [
      text(label, {
        color: accent,
        fontFamily: DISPLAY,
        fontSize: 32,
        fontWeight: 700,
        letterSpacing: "-0.025em",
      }),
      text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 20, fontWeight: 500 }),
    ],
  });

export function flow(steps: Node[], arrowColor: string): ContainerNode {
  return container({
    style: { display: "flex", alignItems: "center", gap: 18, flex: 1 },
    children: steps.flatMap((step, index) =>
      index === 0
        ? [step]
        : [
            text("->", { color: arrowColor, fontFamily: MONO, fontSize: 30, fontWeight: 700 }),
            step,
          ],
    ),
  });
}

export interface TileDims {
  icon: number;
  cut: number;
  pill: number;
  bar: number;
  padX: number;
  padY: number;
}

export function agentTile(c: AgentFigures, dims: TileDims): ContainerNode {
  return container({
    style: {
      flex: 1,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      gap: 14,
      backgroundColor: PALETTE.card,
      border: `2px solid ${PALETTE.border}`,
      borderRadius: 20,
      paddingLeft: dims.padX,
      paddingRight: dims.padX,
      paddingTop: dims.padY,
      paddingBottom: dims.padY,
    },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          container({
            style: { display: "flex", alignItems: "center", gap: 14 },
            children: [
              image({ src: c.icon, width: dims.icon, height: dims.icon }),
              text(c.name, {
                color: PALETTE.ink,
                fontFamily: DISPLAY,
                fontSize: 34,
                fontWeight: 700,
              }),
            ],
          }),
          container({
            style: { display: "flex", alignItems: "center", gap: 12 },
            children: [
              text(c.cut, {
                color: PALETTE.brandBright,
                fontFamily: DISPLAY,
                fontSize: dims.cut,
                fontWeight: 700,
                letterSpacing: "-0.03em",
              }),
              pill(c.speedLabel, {
                color: c.faster ? PALETTE.green : PALETTE.amber,
                bg: c.faster ? PALETTE.greenTint : PALETTE.amberTint,
                border: c.faster ? PALETTE.greenBorder : PALETTE.amberBorder,
                fontSize: dims.pill,
                padX: 14,
                padY: 6,
              }),
            ],
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 10 },
        children: [
          bar(c.defaultPct, PALETTE.barDef, dims.bar),
          bar(c.codemapPct, PALETTE.brand, dims.bar),
        ],
      }),
      text(c.proof, { color: PALETTE.muted, fontFamily: MONO, fontSize: 23, fontWeight: 600 }),
    ],
  });
}

export function portraitShell(
  slideNum: number,
  totalSlides: number,
  headline: string,
  bodyNodes: Node[],
  footerLeft: string | null,
  { titleSize = 46 }: { titleSize?: number } = {},
): ContainerNode {
  return container({
    style: {
      width: 1080,
      height: 1350,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "space-between",
      paddingLeft: 56,
      paddingRight: 56,
      paddingTop: 50,
      paddingBottom: 46,
      gap: 26,
    },
    children: [
      container({
        style: { display: "flex", justifyContent: "space-between", alignItems: "center" },
        children: [
          brandMark(ICONS.logo, LINKS.name, { logo: 42, font: 32, gap: 14 }),
          pill(`${String(slideNum).padStart(2, "0")} / ${String(totalSlides).padStart(2, "0")}`, {
            fontSize: 21,
            padX: 16,
            padY: 6,
          }),
        ],
      }),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: titleSize,
        fontWeight: 700,
        letterSpacing: "-0.035em",
        lineHeight: 1.05,
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 22, flex: 1 },
        children: bodyNodes,
      }),
      cardFooter(footerLeft, LINKS.name, 22),
    ],
  });
}

export const statCard = (
  big: string,
  title: string,
  sub: string,
  pct: number,
  color: string,
  borderColor: string,
  bgTint: string,
): ContainerNode =>
  container({
    style: {
      flex: 1,
      display: "flex",
      alignItems: "center",
      gap: 28,
      backgroundColor: PALETTE.card,
      border: `2px solid ${borderColor}`,
      borderRadius: 22,
      paddingLeft: 28,
      paddingRight: 28,
      paddingTop: 24,
      paddingBottom: 24,
    },
    children: [
      container({
        style: {
          width: 240,
          height: "100%",
          display: "flex",
          justifyContent: "center",
          alignItems: "center",
          backgroundColor: bgTint,
          border: `1.5px solid ${borderColor}`,
          borderRadius: 16,
        },
        children: [
          text(big, {
            color,
            fontFamily: DISPLAY,
            fontSize: 70,
            fontWeight: 700,
            letterSpacing: "-0.04em",
          }),
        ],
      }),
      container({
        style: { display: "flex", flexDirection: "column", gap: 14, flex: 1 },
        children: [
          text(title, {
            color: PALETTE.ink,
            fontFamily: DISPLAY,
            fontSize: 38,
            fontWeight: 700,
            letterSpacing: "-0.025em",
          }),
          bar(pct, color, 18),
          text(sub, { color: PALETTE.muted, fontFamily: MONO, fontSize: 24, fontWeight: 500 }),
        ],
      }),
    ],
  });

export interface CtaLayout {
  width: number;
  height: number;
  gap: number;
  padding: number;
  mark: MarkDims;
  headline: number;
  subline: number;
  command: number;
  logos: LogoRowDims;
  link: string | null;
}

export const LANDSCAPE_CTA: CtaLayout = {
  width: 1920,
  height: 1080,
  gap: 34,
  padding: 80,
  mark: { logo: 76, font: 70, gap: 20 },
  headline: 52,
  subline: 28,
  command: 30,
  logos: LOGO_LG,
  link: null,
};

export const SQUARE_CTA: CtaLayout = {
  width: 1080,
  height: 1080,
  gap: 30,
  padding: 64,
  mark: { logo: 64, font: 58, gap: 16 },
  headline: 44,
  subline: 24,
  command: 24,
  logos: LOGO_MD,
  link: null,
};

export const VERTICAL_CTA: CtaLayout = {
  width: 1080,
  height: 1920,
  gap: 44,
  padding: 72,
  mark: { logo: 84, font: 74, gap: 22 },
  headline: 50,
  subline: 28,
  command: 26,
  logos: LOGO_MD,
  link: LINKS.site,
};

export function ctaCard(layout: CtaLayout, headline: string, subline: string): ContainerNode {
  return container({
    style: {
      width: layout.width,
      height: layout.height,
      backgroundColor: PALETTE.bg,
      display: "flex",
      flexDirection: "column",
      justifyContent: "center",
      alignItems: "center",
      gap: layout.gap,
      padding: layout.padding,
    },
    children: [
      brandMark(ICONS.logo, LINKS.name, layout.mark),
      text(headline, {
        color: PALETTE.ink,
        fontFamily: DISPLAY,
        fontSize: layout.headline,
        fontWeight: 700,
        letterSpacing: "-0.03em",
        lineHeight: 1.05,
      }),
      text(subline, {
        color: PALETTE.brandBright,
        fontFamily: MONO,
        fontSize: layout.subline,
        fontWeight: 700,
      }),
      container({
        style: {
          display: "flex",
          flexDirection: "column",
          gap: 14,
          backgroundColor: PALETTE.terminal,
          border: `2px solid ${PALETTE.brandBorder}`,
          borderRadius: 20,
          padding: 32,
        },
        children: [
          { command: LINKS.brewInstall, color: PALETTE.ink },
          { command: LINKS.quickstart, color: PALETTE.green },
        ].map(({ command, color }) =>
          text(`$ ${command}`, {
            color,
            fontFamily: MONO,
            fontSize: layout.command,
            fontWeight: 700,
          }),
        ),
      }),
      agentLogoRow(LOGO_ICONS, layout.logos),
      ...(layout.link === null
        ? []
        : [
            text(layout.link, {
              color: PALETTE.brandBright,
              fontFamily: MONO,
              fontSize: 28,
              fontWeight: 600,
            }),
          ]),
    ],
  });
}
