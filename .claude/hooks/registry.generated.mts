import { format } from "./PostToolUse/format.mts";
import { lint } from "./PostToolUse/lint.mts";
import { typecheck } from "./Stop/typecheck.mts";

export const EVENTS = [
  { event: "PostToolUse", actions: [format, lint] },
  { event: "Stop", actions: [typecheck] },
];
