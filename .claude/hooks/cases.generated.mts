import { formatCases } from "./PostToolUse/format.cases.mts";
import { lintCases } from "./PostToolUse/lint.cases.mts";
import { cargoCheckCases } from "./Stop/cargo-check.cases.mts";
import { typecheckCases } from "./Stop/typecheck.cases.mts";

await formatCases();
await lintCases();
await cargoCheckCases();
await typecheckCases();
