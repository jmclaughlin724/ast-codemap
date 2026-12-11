/**
 * Decides whether an agent's free-text answer names one file of a corpus, which
 * `scripts/bench-headless-agents.mts` grades answers by.
 */

function isPathChar(c: string | undefined): boolean {
  if (c === undefined) return false;
  return (
    "/._-@$+".includes(c) ||
    (c >= "0" && c <= "9") ||
    (c >= "a" && c <= "z") ||
    (c >= "A" && c <= "Z")
  );
}

/**
 * True when `text` names the file `path` of `tracked` unambiguously: some whole path in the text
 * is `path`, ends with `/<path>` (an absolute or worktree path), or is a suffix of `path` that
 * starts at a segment and that no other tracked file ends with.
 */
export function namesFile(text: string, path: string, tracked: string[]): boolean {
  const segments = path.split("/");
  // Shortest suffix first.
  const unique = segments
    .map((_, i) => segments.slice(segments.length - 1 - i).join("/"))
    .find((suffix) => tracked.filter((t) => t === suffix || t.endsWith(`/${suffix}`)).length === 1);
  if (unique === undefined) {
    throw new Error(`${path} is not one tracked file of the corpus`);
  }
  for (let at = text.indexOf(unique); at !== -1; at = text.indexOf(unique, at + 1)) {
    const end = at + unique.length;
    const next = text[end];
    // A path ends where no path character follows, or at a sentence's closing period.
    const closed = !isPathChar(next) || (next === "." && !isPathChar(text[end + 1]));
    let start = at;
    while (isPathChar(text[start - 1])) start -= 1;
    const token = text.slice(start, end);
    if (closed && (token === path || path.endsWith(`/${token}`) || token.endsWith(`/${path}`))) {
      return true;
    }
  }
  return false;
}
