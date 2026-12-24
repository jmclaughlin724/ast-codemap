import { validatePostToolUseHookInput } from "../../../schema-validation.mts";
import { readEvent, respond, run } from "../protocol/event.mts";
import { format } from "./format.mts";
import { lint } from "./lint.mts";

const event = readEvent(validatePostToolUseHookInput);
respond("PostToolUse", [...run(format, event), ...run(lint, event)]);
