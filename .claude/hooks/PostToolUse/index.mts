import { CODECS, readEvent, respond, run } from "../protocol/event.mts";
import { lint } from "./lint.mts";
import { format } from "./format.mts";

const event = readEvent(CODECS.PostToolUse);
respond("PostToolUse", [...run(lint, event), ...run(format, event)]);
