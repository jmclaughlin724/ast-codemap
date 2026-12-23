import { validatePostToolUseHookInput } from "../../../schema-validation.mts";
import { readEvent, respond, run } from "../protocol/event.mts";
import { lint } from "./lint.mts";
import { format } from "./format.mts";

const event = readEvent(validatePostToolUseHookInput);
respond("PostToolUse", [...run(lint, event), ...run(format, event)]);
