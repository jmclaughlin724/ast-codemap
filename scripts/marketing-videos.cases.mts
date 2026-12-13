import assert from "node:assert/strict";
import { test } from "node:test";
import { container } from "takumi-js/helpers";
import { buildFfconcatManifest, sampleTimeline } from "./marketing/videos.ts";

void test("buildFfconcatManifest emits relative frame filenames and rejects path/quote characters", () => {
  const manifest = buildFfconcatManifest([
    { fileName: "frame_0000.png", duration: 0.25 },
    { fileName: "frame_0001.png", duration: 2.2 },
  ]);
  assert.equal(
    manifest,
    [
      "ffconcat version 1.0",
      "file 'frame_0000.png'",
      "duration 0.25",
      "file 'frame_0001.png'",
      "duration 2.2",
      "file 'frame_0001.png'",
      "",
    ].join("\n"),
  );
  assert.throws(() => buildFfconcatManifest([]));
  assert.throws(() => buildFfconcatManifest([{ fileName: "/tmp/o'brien/frame.png", duration: 1 }]));
  assert.throws(() => buildFfconcatManifest([{ fileName: "frame'0.png", duration: 1 }]));
});

void test("sampleTimeline holds the final frame duration and builds frames lazily on demand", () => {
  const frames = sampleTimeline(1.0, 0.5, 3.0, () => container({ children: [] }));
  assert.equal(frames.length, 3);
  assert.equal(frames[0]?.duration, 0.5);
  assert.equal(frames[1]?.duration, 0.5);
  assert.equal(frames[2]?.duration, 3.0);
});
