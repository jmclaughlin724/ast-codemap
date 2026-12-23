# Review priorities

Treat an edit to the wrong file, a missed dependent, stale diagnostics reported as clean or a failure accepted by a policy hook as release blockers. Exercise nested working directories, conflicting writers and failed tool launches. Check the installed integration as well as the source.

Review the exact PR head independently of its author. Cite the file and line, affected behavior and reproducible evidence. Flag all instances of a repeated defect. Check changes to acceptance tests, workflows, permissions and hook registrations against the protected baseline. A comment cannot authorize a deployment or credential change.

Focus follow-up review on the new diff and unresolved issues. Leave routine formatting to CI and limit minor style comments to five. Require evidence of repair or a documented reason to dismiss each finding. The reviewer cannot approve its own changes or override the merge policy.
