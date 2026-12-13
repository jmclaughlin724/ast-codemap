import { CODECS, readEvent, respond, run } from "../protocol/event.mts";
import { cargoCheck } from "./cargo-check.mts";
import { policy } from "./policy.mts";
import { typecheck } from "./typecheck.mts";

const event = readEvent(CODECS.Stop);
if (!event.stop_hook_active) {
  respond("Stop", [...run(cargoCheck, event), ...run(policy, event), ...run(typecheck, event)]);
}
