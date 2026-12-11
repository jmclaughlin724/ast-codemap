import { CODECS, readEvent, respond, run } from "../protocol/event.mts";
import { typecheck } from "./typecheck.mts";

const event = readEvent(CODECS.Stop);
if (!event.stop_hook_active) {
  respond("Stop", [...run(typecheck, event)]);
}
