import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { HERMES_REVISION_IMPORTS_SHA256, HERMES_REVISION } from "./hermes-source.mts";

export async function setupHermes(
  root: string,
  remote: string,
  revision: string,
  expectedDigest: string,
  timeoutMs = 180_000,
): Promise<void> {
  const source = join(root, "hermes-imports");
  const cached = lstatSync(source, { throwIfNoEntry: false });
  if (cached && !cached.isDirectory())
    throw new Error(`Invalid Hermes import directory: ${source}`);
  mkdirSync(root, { recursive: true });
  const stage = mkdtempSync(join(root, ".hermes-"));
  const candidate = cached ? source : join(stage, "imports");
  try {
    if (!cached) {
      const localKeys = new Set(
        execFileSync("git", ["rev-parse", "--local-env-vars"], { encoding: "utf8", timeout: 5000 })
          .trim()
          .split("\n"),
      );
      const env = {
        ...Object.fromEntries(Object.entries(process.env).filter(([key]) => !localKeys.has(key))),
        GIT_TERMINAL_PROMPT: "0",
      };
      const commands = [
        ["init", "--quiet"],
        ["remote", "add", "origin", remote],
        ["fetch", "--no-tags", "--depth=1", "--filter=blob:none", "origin", revision],
        ["sparse-checkout", "set", "--no-cone", "/agent/", "/hermes_cli/"],
        ["read-tree", "-m", "-u", revision],
      ];
      await commands.reduce(async (previous, args) => {
        await previous;
        const operation = `Hermes ${revision}: git ${args[0]}`;
        console.log(operation);
        const started = Date.now();
        await new Promise<void>((resolveStep, reject) => {
          const child = spawn("git", args, {
            cwd: stage,
            detached: true,
            env,
            stdio: ["ignore", "pipe", "pipe"],
          });
          child.stdout.pipe(process.stdout, { end: false });
          child.stderr.pipe(process.stderr, { end: false });
          let timedOut = false;
          let failure: Error | undefined;
          const timer = setTimeout(() => {
            timedOut = true;
            if (child.pid !== undefined) {
              try {
                process.kill(-child.pid, "SIGKILL");
              } catch (error) {
                failure = new Error(`${operation}: failed to stop the process group`, {
                  cause: error,
                });
              }
            }
          }, timeoutMs);
          child.once("error", (error) => {
            failure = error;
          });
          child.once("close", (code, signal) => {
            clearTimeout(timer);
            if (timedOut || failure || code !== 0) {
              const reason = timedOut ? "timeout" : "failed";
              reject(
                Object.assign(
                  new Error(
                    `${operation} ${reason} after ${String(Date.now() - started)} ms (exit ${String(code)}, signal ${String(signal)})`,
                    { cause: failure },
                  ),
                  { status: timedOut ? 124 : code || 1 },
                ),
              );
            } else resolveStep();
          });
        });
      }, Promise.resolve());
      mkdirSync(candidate);
      for (const name of ["agent", "hermes_cli"])
        renameSync(join(stage, name), join(candidate, name));
    }
    const hash = createHash("sha256");
    for (const path of readdirSync(candidate, { recursive: true, encoding: "utf8" }).toSorted()) {
      const file = join(candidate, path);
      const stat = lstatSync(file);
      if (stat.isDirectory()) continue;
      if (!stat.isFile()) throw new Error(`Invalid Hermes package entry: ${path}`);
      hash
        .update(path)
        .update("\0")
        .update(createHash("sha256").update(readFileSync(file)).digest());
    }
    const actual = createHash("sha256")
      .update(revision)
      .update("\0")
      .update(hash.digest())
      .digest("hex");
    if (actual !== expectedDigest)
      throw new Error(`Hermes imports SHA-256 mismatch: expected ${expectedDigest}, got ${actual}`);
    if (!cached) renameSync(candidate, source);
    console.log(`Verified ${cached ? "cached" : "fresh"} Hermes ${revision} SHA-256 ${actual}`);
  } catch (error) {
    try {
      rmSync(stage, { recursive: true });
    } catch (cleanup) {
      throw new AggregateError([error, cleanup], "Hermes setup and cleanup failed", {
        cause: cleanup,
      });
    }
    throw error;
  }
  rmSync(stage, { recursive: true });
}

if (import.meta.main) {
  try {
    await setupHermes(
      resolve("target/python"),
      "https://github.com/NousResearch/hermes-agent.git",
      HERMES_REVISION,
      HERMES_REVISION_IMPORTS_SHA256,
    );
  } catch (error) {
    const status =
      error instanceof Error &&
      "status" in error &&
      typeof error.status === "number" &&
      error.status > 0
        ? error.status
        : 1;
    const message = error instanceof Error ? error.message : String(error);
    console.error(error);
    process.exitCode = status;
    const summary = process.env["GITHUB_STEP_SUMMARY"];
    if (summary) {
      const safe = message.replaceAll("%", "%25").replaceAll("\r", "%0D").replaceAll("\n", "%0A");
      console.error(`::error file=scripts/setup-hermes.mts,title=Hermes setup failed::${safe}`);
      appendFileSync(summary, `Hermes ${HERMES_REVISION}: ${safe} (status ${String(status)})\n`);
    }
  }
}
