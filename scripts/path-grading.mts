function isPathChar(c: string | undefined): boolean {
  if (c === undefined) return false;
  return (
    "/._-@$+".includes(c) ||
    (c >= "0" && c <= "9") ||
    (c >= "a" && c <= "z") ||
    (c >= "A" && c <= "Z")
  );
}

const suffixCountCache = new WeakMap<readonly string[], Map<string, number>>();

function suffixCountsFor(tracked: readonly string[]): Map<string, number> {
  const cached = suffixCountCache.get(tracked);
  if (cached !== undefined) {
    return cached;
  }
  const counts = new Map<string, number>();
  for (const file of tracked) {
    const parts = file.split("/");
    for (let i = parts.length - 1; i >= 0; i -= 1) {
      const suffix = parts.slice(i).join("/");
      counts.set(suffix, (counts.get(suffix) ?? 0) + 1);
    }
  }
  suffixCountCache.set(tracked, counts);
  return counts;
}

export function namesFile(text: string, path: string, tracked: readonly string[]): boolean {
  const counts = suffixCountsFor(tracked);
  const segments = path.split("/");
  const unique = segments
    .map((_, i) => segments.slice(segments.length - 1 - i).join("/"))
    .find((suffix) => counts.get(suffix) === 1);
  if (unique === undefined) {
    throw new Error(`${path} is not one tracked file of the corpus`);
  }
  for (let at = text.indexOf(unique); at !== -1; at = text.indexOf(unique, at + 1)) {
    const end = at + unique.length;
    const next = text[end];
    const closed =
      !isPathChar(next) || (next === "." && (!isPathChar(text[end + 1]) || text[end + 1] === "."));
    let start = at;
    while (isPathChar(text[start - 1])) start -= 1;
    const token = text.slice(start, end);
    if (closed && (token === path || path.endsWith(`/${token}`) || token.endsWith(`/${path}`))) {
      return true;
    }
  }
  return false;
}
