#!/usr/bin/env oxnode

import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  globSync,
  mkdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { render } from "takumi-js";
import { googleFonts } from "takumi-js/helpers";
import { BYTES } from "../components/scripts/format.ts";
import { FONT_FAMILIES, REPO_ROOT } from "./generated-inputs.mts";
import {
  buildCard01Anatomy,
  buildCard02Scorecard,
  buildCard03DecisionMatrix,
  buildCard04Ecosystem,
  buildCard05PreToolUseShot,
  buildCard06SqlCrossLangShot,
  buildCard07BoundariesShot,
  buildLinkedInSlide01,
  buildLinkedInSlide02,
  buildLinkedInSlide03,
  buildLinkedInSlide04,
} from "./marketing/cards.ts";
import { INPUT_HASHES, RACE_DEFAULT_SEC } from "./marketing/data.ts";
import { buildJpegCarouselPdf } from "./marketing/pdf.ts";
import {
  encodeMp4ToGif,
  encodeSlidesToMp4,
  probeVideo,
  renderBattleRoyaleFrame,
  renderCoChangeFrame,
  renderContextCrushFrame,
  renderGuardrailFluidFrame,
  renderRaceFrame,
  renderVerticalShortContext,
  renderVerticalShortGrepLie,
  renderZeroTouchFrame,
  sampleTimeline,
} from "./marketing/videos.ts";
import type { SlideFrame } from "./marketing/videos.ts";
import type {
  MarketingDocument,
  MarketingGif,
  MarketingManifest,
  MarketingVideo,
} from "./report-types.ts";
import { validateMarketingManifest } from "./validators.mts";

if (!import.meta.filename.endsWith(".mts")) {
  throw new Error(
    `Marketing generator must execute from a .mts module, got ${import.meta.filename}`,
  );
}

const ASSETS_DIR = join(REPO_ROOT, "marketing", "assets");
const IMG_DIR = join(ASSETS_DIR, "images");
const VID_DIR = join(ASSETS_DIR, "videos");
const GIF_DIR = join(ASSETS_DIR, "gifs");
const RECEIPTS_DIR = join(ASSETS_DIR, "receipts");
const CAROUSEL_PDF_FILE = "codemap-linkedin-carousel.pdf";
const CAROUSEL_PDF_PATH = join(ASSETS_DIR, CAROUSEL_PDF_FILE);
const MANIFEST_PATH = join(ASSETS_DIR, "manifest.json");

function hashDocument(relFile: string): MarketingDocument {
  const bytes = readFileSync(join(ASSETS_DIR, relFile));
  return {
    file: relFile,
    bytes: bytes.byteLength,
    sha256: createHash("sha256").update(bytes).digest("hex"),
  };
}

function buildRaceFrames(): SlideFrame[] {
  const frames: SlideFrame[] = [];
  for (let i = 0; i <= 72; i += 1) {
    frames.push({
      node: renderRaceFrame((i / 72) * RACE_DEFAULT_SEC, "race"),
      duration: i === 72 ? 2.2 : 0.25,
    });
  }
  frames.push({ node: renderRaceFrame(RACE_DEFAULT_SEC, "cta"), duration: 3.6 });
  return frames;
}

interface VideoSpec {
  file: string;
  gif: { file: string; width: number } | null;
  publicMedia: boolean;
  width: number;
  height: number;
  buildFrames: () => SlideFrame[];
}

function marketingAssetsUpToDate(): boolean {
  if (!existsSync(MANIFEST_PATH)) {
    return false;
  }
  const parsed: unknown = JSON.parse(readFileSync(MANIFEST_PATH, "utf8"));
  if (!validateMarketingManifest(parsed)) {
    return false;
  }
  if (
    parsed.benchmarks_sha256 !== INPUT_HASHES.benchmarks_sha256 ||
    parsed.visual_widgets_sha256 !== INPUT_HASHES.visual_widgets_sha256 ||
    parsed.oracle_sha256 !== INPUT_HASHES.oracle_sha256 ||
    parsed.config_sha256 !== INPUT_HASHES.config_sha256
  ) {
    return false;
  }
  const declared = [
    ...parsed.images.map((entry) => entry.file),
    ...parsed.videos.map((entry) => entry.file),
    ...parsed.gifs.map((entry) => entry.file),
    ...parsed.documents.map((entry) => entry.file),
  ];
  if (declared.some((rel) => !existsSync(join(ASSETS_DIR, rel)))) {
    return false;
  }
  for (const doc of parsed.documents) {
    const bytes = readFileSync(join(ASSETS_DIR, doc.file));
    if (
      bytes.byteLength !== doc.bytes ||
      createHash("sha256").update(bytes).digest("hex") !== doc.sha256
    ) {
      return false;
    }
  }
  const receiptFiles = globSync("*", { cwd: RECEIPTS_DIR })
    .filter((name) => statSync(join(RECEIPTS_DIR, name)).isFile())
    .map((name) => `receipts/${name}`);
  const docFiles = new Set(parsed.documents.map((entry) => entry.file));
  if (receiptFiles.some((rel) => !docFiles.has(rel))) {
    return false;
  }
  return true;
}

async function main(): Promise<void> {
  if (!process.argv.includes("--force") && marketingAssetsUpToDate()) {
    console.log(
      `✓ ${MANIFEST_PATH} up to date (input hashes and assets match; pass --force to re-render)`,
    );
    return;
  }
  mkdirSync(IMG_DIR, { recursive: true });
  mkdirSync(VID_DIR, { recursive: true });
  mkdirSync(GIF_DIR, { recursive: true });

  console.log("Loading Hanken Grotesk & IBM Plex Mono fonts via takumi-js...");
  const fonts = await googleFonts(FONT_FAMILIES);

  const imageSpecs = [
    {
      file: "01-anatomy-missed-blast-radius.png",
      width: 1600,
      height: 900,
      node: buildCard01Anatomy(),
    },
    {
      file: "02-headless-agent-scorecard.png",
      width: 1600,
      height: 900,
      node: buildCard02Scorecard(),
    },
    {
      file: "03-codemap-vs-lsp-grep-rag.png",
      width: 1600,
      height: 900,
      node: buildCard03DecisionMatrix(),
    },
    {
      file: "04-ecosystem-architecture.png",
      width: 1600,
      height: 900,
      node: buildCard04Ecosystem(),
    },
    {
      file: "05-terminal-shot-pretooluse-hook.png",
      width: 1600,
      height: 900,
      node: buildCard05PreToolUseShot(),
    },
    {
      file: "06-terminal-shot-sql-cross-lang.png",
      width: 1600,
      height: 900,
      node: buildCard06SqlCrossLangShot(),
    },
    {
      file: "07-terminal-shot-boundaries-toml.png",
      width: 1600,
      height: 900,
      node: buildCard07BoundariesShot(),
    },
    { file: "linkedin-slide-01-hook.png", width: 1080, height: 1350, node: buildLinkedInSlide01() },
    {
      file: "linkedin-slide-02-agent-proof.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide02(),
    },
    {
      file: "linkedin-slide-03-guardrails.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide03(),
    },
    {
      file: "linkedin-slide-04-local-rollout.png",
      width: 1080,
      height: 1350,
      node: buildLinkedInSlide04(),
    },
  ];

  const imageManifest = await Promise.all(
    imageSpecs.map(async (spec) => {
      const buf = await render(spec.node, {
        fonts,
        format: "png",
        width: spec.width,
        height: spec.height,
      });
      const outPath = join(IMG_DIR, spec.file);
      writeFileSync(outPath, buf);
      console.log(
        `✓ PNG ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${BYTES.format(buf.length)})`,
      );
      return {
        file: `images/${spec.file}`,
        width: spec.width,
        height: spec.height,
        bytes: buf.length,
      };
    }),
  );

  const videoSpecs: VideoSpec[] = [
    {
      file: "agent-race-grafana-1080p.mp4",
      gif: { file: "agent-race-grafana.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      buildFrames: buildRaceFrames,
    },
    {
      file: "lifecycle-guardrails-square.mp4",
      gif: { file: "lifecycle-guardrails-square.gif", width: 760 },
      publicMedia: true,
      width: 1080,
      height: 1080,
      buildFrames: () => [
        ...sampleTimeline(14.5, 0.35, 0.35, renderGuardrailFluidFrame),
        { node: renderGuardrailFluidFrame(15.0), duration: 3.2 },
      ],
    },
    {
      file: "zero-touch-install-1080p.mp4",
      gif: { file: "zero-touch-install.gif", width: 1040 },
      publicMedia: false,
      width: 1920,
      height: 1080,
      buildFrames: () => [
        ...sampleTimeline(12.2, 0.3, 0.3, renderZeroTouchFrame),
        { node: renderZeroTouchFrame(13.0), duration: 3.0 },
      ],
    },
    {
      file: "agent-battle-royale-1080p.mp4",
      gif: { file: "agent-battle-royale.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      buildFrames: () => [
        ...sampleTimeline(12.6, 0.3, 2.7, renderBattleRoyaleFrame),
        { node: renderBattleRoyaleFrame(16.0), duration: 3.2 },
      ],
    },
    {
      file: "polyglot-sql-cochange-1080p.mp4",
      gif: { file: "polyglot-sql-cochange.gif", width: 1040 },
      publicMedia: true,
      width: 1920,
      height: 1080,
      buildFrames: () => [
        ...sampleTimeline(12.0, 0.35, 1.8, renderCoChangeFrame),
        { node: renderCoChangeFrame(14.5), duration: 3.2 },
      ],
    },
    {
      file: "pagerank-context-crush-square.mp4",
      gif: { file: "pagerank-context-crush-square.gif", width: 760 },
      publicMedia: true,
      width: 1080,
      height: 1080,
      buildFrames: () => [
        ...sampleTimeline(11.0, 0.3, 1.8, renderContextCrushFrame),
        { node: renderContextCrushFrame(13.5), duration: 3.2 },
      ],
    },
    {
      file: "vertical-short-grep-lie-9x16.mp4",
      gif: null,
      publicMedia: false,
      width: 1080,
      height: 1920,
      buildFrames: () => [
        ...sampleTimeline(14.0, 0.35, 1.6, renderVerticalShortGrepLie),
        { node: renderVerticalShortGrepLie(16.0), duration: 3.4 },
      ],
    },
    {
      file: "vertical-short-context-9x16.mp4",
      gif: null,
      publicMedia: false,
      width: 1080,
      height: 1920,
      buildFrames: () => [
        ...sampleTimeline(12.4, 0.35, 1.4, renderVerticalShortContext),
        { node: renderVerticalShortContext(14.5), duration: 3.2 },
      ],
    },
  ];

  const videoManifest: MarketingVideo[] = [];
  const gifManifest: MarketingGif[] = [];

  await videoSpecs.reduce(
    (chain, spec) =>
      chain.then(async () => {
        const frames = spec.buildFrames();
        const outPath = join(VID_DIR, spec.file);
        console.log(`Rendering ${String(frames.length)} keyframes -> ${spec.file}...`);
        await encodeSlidesToMp4({
          fonts,
          width: spec.width,
          height: spec.height,
          frames,
          outPath,
        });
        const bytes = statSync(outPath).size;
        const probed = probeVideo(outPath);
        videoManifest.push({
          file: `videos/${spec.file}`,
          width: spec.width,
          height: spec.height,
          fps: probed.fps,
          duration_s: probed.duration_s,
          bytes,
        });
        console.log(
          `✓ MP4 ${spec.file} (${String(spec.width)}×${String(spec.height)}, ${String(probed.duration_s)} s, ${BYTES.format(bytes)})`,
        );

        if (spec.gif) {
          const gifPath = join(GIF_DIR, spec.gif.file);
          encodeMp4ToGif(outPath, gifPath, spec.gif.width);
          const gifBytes = statSync(gifPath).size;
          gifManifest.push({
            file: `gifs/${spec.gif.file}`,
            width: spec.gif.width,
            bytes: gifBytes,
          });
          console.log(
            `✓ GIF ${spec.gif.file} (${String(spec.gif.width)}px wide, ${BYTES.format(gifBytes)})`,
          );
        }
        return undefined;
      }),
    Promise.resolve(),
  );

  const carouselSlideSpecs = imageSpecs.filter((spec) => spec.file.startsWith("linkedin-slide-"));
  const carouselJpegs = await Promise.all(
    carouselSlideSpecs.map(async (spec) => ({
      width: spec.width,
      height: spec.height,
      bytes: await render(spec.node, {
        fonts,
        format: "jpeg",
        quality: 92,
        width: spec.width,
        height: spec.height,
      }),
    })),
  );
  const carouselPdf = buildJpegCarouselPdf(carouselJpegs);
  writeFileSync(CAROUSEL_PDF_PATH, carouselPdf);
  console.log(
    `✓ PDF ${CAROUSEL_PDF_FILE} (${String(carouselJpegs.length)} slides, ${BYTES.format(carouselPdf.byteLength)})`,
  );

  const receiptFiles = globSync("*", { cwd: RECEIPTS_DIR })
    .filter((name) => statSync(join(RECEIPTS_DIR, name)).isFile())
    .toSorted()
    .map((name) => `receipts/${name}`);
  const documentManifest: MarketingDocument[] = [
    hashDocument(CAROUSEL_PDF_FILE),
    ...receiptFiles.map((relFile) => hashDocument(relFile)),
  ];

  const manifest: MarketingManifest = {
    ...INPUT_HASHES,
    images: imageManifest,
    videos: videoManifest,
    gifs: gifManifest,
    documents: documentManifest,
  };
  writeFileSync(MANIFEST_PATH, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
  console.log(`✓ Wrote ${MANIFEST_PATH}`);

  const publicMediaDir = join(REPO_ROOT, "public", "media");
  mkdirSync(publicMediaDir, { recursive: true });
  const publicVideos = videoSpecs.filter((spec) => spec.publicMedia);
  for (const spec of publicVideos) {
    copyFileSync(join(VID_DIR, spec.file), join(publicMediaDir, spec.file));
  }
  console.log(`✓ Synced ${String(publicVideos.length)} MP4 videos to ${publicMediaDir}`);
}

main().catch((err: unknown) => {
  console.error(err);
  process.exit(1);
});
