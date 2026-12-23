import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync } from "node:fs";
import { join } from "node:path";

const args = process.argv.slice(2);
if (args.length > 1 || (args.length === 1 && args[0] !== "--allow-dirty")) {
  throw new Error("Usage: npm run check:package [-- --allow-dirty]");
}
const name = "ast-codemap";
const target = "target/publish-verify";
const metadata = execFileSync("cargo", [
  "metadata",
  "--locked",
  "--no-deps",
  "--format-version",
  "1",
]);
const version = execFileSync(
  "jq",
  [
    "-er",
    "--arg",
    "name",
    name,
    "[.packages[] | select(.name == $name)] | select(length == 1) | .[0].version | strings | select(length > 0)",
  ],
  { input: metadata, encoding: "utf8" },
).trim();
const crate = `${name}-${version}`;
const archive = join(target, "package", `${crate}.crate`);
const before = lstatSync(archive, { bigint: true, throwIfNoEntry: false });
if (before && !before.isFile()) throw new Error(`Invalid Cargo artifact: ${archive}`);
const options = ["--locked", "-p", name, "--target-dir", target, ...args];
console.log(`Packaging ${crate} into ${target}`);
execFileSync("cargo", ["package", ...options], { stdio: "inherit" });
const after = lstatSync(archive, { bigint: true, throwIfNoEntry: false });
if (
  !after?.isFile() ||
  after.size === 0n ||
  (before && before.ino === after.ino && before.ctimeNs === after.ctimeNs)
) {
  throw new Error(`Cargo did not produce a fresh nonempty archive: ${archive}`);
}
for (const notice of [
  "LICENSE",
  "LICENSE-oxc",
  "LICENSE-oxcgen",
  "licenses/unicode-id-start-1.1.2/LICENSE-MIT",
  "licenses/unicode-id-start-1.1.2/LICENSE-UNICODE",
]) {
  console.log(`Verifying ${notice} in ${archive}`);
  const expected = readFileSync(notice);
  const packed = execFileSync("tar", ["-xOzf", archive, `${crate}/${notice}`]);
  if (!expected.length || !packed.equals(expected))
    throw new Error(`Empty or modified ${notice} in ${archive}`);
}
console.log(`Checking ${crate} publication without upload`);
execFileSync("cargo", ["publish", "--dry-run", ...options], { stdio: "inherit" });
