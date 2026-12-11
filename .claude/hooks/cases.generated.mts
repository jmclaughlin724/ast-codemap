import { formatCases } from "./PostToolUse/format.cases.mts";
import { lintCases } from "./PostToolUse/lint.cases.mts";
import { typecheckCases } from "./Stop/typecheck.cases.mts";

await formatCases();
await lintCases();
await typecheckCases();
