import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { REPO_ROOT } from "./generated-inputs.mts";

export type CorpusLanguage = "python" | "go" | "rust";

export interface Corpus {
  name: string;
  repo: string;
  commit: string;
  language: CorpusLanguage;
}

export const CORPORA: Corpus[] = [
  {
    name: "requests",
    repo: "psf/requests",
    commit: "76dfda3dbbe33933fa68700320ad889a3b97aa6a",
    language: "python",
  },
  {
    name: "fzf",
    repo: "junegunn/fzf",
    commit: "75bf7e10a37a1083bad048e520b61214652773a8",
    language: "go",
  },
  {
    name: "ripgrep",
    repo: "BurntSushi/ripgrep",
    commit: "3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f",
    language: "rust",
  },
  {
    name: "gh-cli",
    repo: "cli/cli",
    commit: "402901daf95f1035868ff9b3ca73ed4e5a9c9e5c",
    language: "go",
  },
];

export const BENCH_ROOT = join(REPO_ROOT, "target", "bench");
export const CODEMAP_BIN = join(REPO_ROOT, "scripts", "codemap");

export function corpusDir(corpus: Corpus): string {
  return join(BENCH_ROOT, corpus.name);
}

function git(dir: string, args: string[]): string {
  return execFileSync("git", ["-C", dir, ...args], { encoding: "utf8" }).trim();
}

export function ensureCorpus(corpus: Corpus): string {
  const dir = corpusDir(corpus);
  if (!existsSync(join(dir, ".git"))) {
    mkdirSync(BENCH_ROOT, { recursive: true });
    execFileSync("git", ["clone", "-q", "--no-checkout", `https://github.com/${corpus.repo}`, dir]);
    git(dir, ["-c", "advice.detachedHead=false", "checkout", "-q", corpus.commit]);
  }
  const head = git(dir, ["rev-parse", "HEAD"]);
  if (head !== corpus.commit) {
    throw new Error(
      `${dir} is at ${head}, not ${corpus.commit}; remove it so the pinned commit is cloned`,
    );
  }
  if (git(dir, ["rev-parse", "--is-shallow-repository"]) === "true") {
    throw new Error(`${dir} is a shallow clone; remove it so the full history is cloned`);
  }
  if (!existsSync(join(dir, ".codemap.toml"))) {
    execFileSync(CODEMAP_BIN, ["init", "--root", dir], { stdio: ["ignore", "ignore", "inherit"] });
  }
  return dir;
}

export function corpusByName(name: string): Corpus {
  const corpus = CORPORA.find((entry) => entry.name === name);
  if (corpus === undefined) {
    throw new Error(
      `no corpus named ${name}; scripts/corpora.mts lists ${CORPORA.map((entry) => entry.name).join(", ")}`,
    );
  }
  return corpus;
}
