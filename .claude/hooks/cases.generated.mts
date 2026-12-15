import { formatCases } from "./PostToolUse/format.cases.mts";
import { lintCases } from "./PostToolUse/lint.cases.mts";
import { antigravityCases } from "./antigravity/antigravity.cases.mts";

await Promise.all([formatCases(), lintCases(), antigravityCases()]);
