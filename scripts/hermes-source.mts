const pinned = "3158e0779add50282a6fa69e16e4eb2a26a9a623";
const tag = process.env["HERMES_TAG"];
const repository = process.env["GITHUB_REPOSITORY"];
const drift =
  process.env["GITHUB_ACTIONS"] === "true" &&
  repository &&
  process.env["GITHUB_WORKFLOW_REF"]?.startsWith(
    `${repository}/.github/workflows/schema-drift.yml@`,
  );
if (tag !== undefined && tag !== pinned && (!drift || !tag.trim() || tag.trim() !== tag))
  throw new Error("Hermes revision override is only permitted in the schema drift workflow");
export const HERMES_REVISION = tag ?? pinned;
export const HERMES_REVISION_IMPORTS_SHA256 =
  "82ba615af3befc3f905f8bb49ec57e40790adfde315e0bffd89bac49c0ea0cab";
