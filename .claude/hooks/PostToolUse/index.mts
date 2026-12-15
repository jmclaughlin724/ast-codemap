import { validatePostToolUseHookInput } from "../../../scripts/validators.mts";
import { readEvent, respond, run } from "../protocol/event.mts";
import { lint } from "./lint.mts";
import { format } from "./format.mts";

const event = readEvent(validatePostToolUseHookInput);
respond("PostToolUse", [...run(lint, event), ...run(format, event)]);
