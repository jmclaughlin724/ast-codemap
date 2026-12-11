import { relative, sep } from "node:path";
import { definePlugin, defineRule } from "@oxlint/plugins";
import type { Rule } from "@oxlint/plugins";
import budget from "./comment-budget.json" with { type: "json" };

export function commentBudgetRule(allowed: Map<string, number>): Rule {
  return defineRule({
    meta: {
      type: "suggestion",
      docs: {
        description:
          "Refuses every comment beyond the file's entry in lint/comment-budget.json, and an entry above the file's count.",
      },
      messages: {
        over: "{{path}} holds {{count}} comments and lint/comment-budget.json allows {{allowed}}. Delete this comment: put a decision it records in docs/adr/ and a workaround it excuses in an issue (/delete-comment).",
        under:
          "{{path}} holds {{count}} comments and lint/comment-budget.json allows {{allowed}}. Lower its entry to {{count}}, or remove the entry at 0.",
        remove: "Delete this comment.",
      },
      hasSuggestions: true,
      schema: [],
    },
    create(context) {
      return {
        Program() {
          const path = relative(context.cwd, context.physicalFilename).split(sep).join("/");
          const comments = context.sourceCode
            .getAllComments()
            .filter((comment) => comment.type !== "Shebang");
          const limit = allowed.get(path) ?? 0;
          const data = { path, count: comments.length, allowed: limit };
          if (comments.length > limit) {
            for (const comment of comments) {
              context.report({
                node: comment,
                messageId: "over",
                data,
                suggest: [
                  { messageId: "remove", fix: (fixer) => fixer.removeRange(comment.range) },
                ],
              });
            }
          } else if (comments.length < limit) {
            context.report({ loc: { line: 1, column: 0 }, messageId: "under", data });
          }
        },
      };
    },
  });
}

export default definePlugin({
  meta: { name: "comments" },
  rules: { budget: commentBudgetRule(new Map(Object.entries(budget))) },
});
