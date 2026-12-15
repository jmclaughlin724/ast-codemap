import { format } from "./PostToolUse/format.mts";
import { lint } from "./PostToolUse/lint.mts";

export const EVENTS = [{ event: "PostToolUse", actions: [format, lint] }];
