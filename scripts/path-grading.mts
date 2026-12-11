function isPathChar(c: string | undefined): boolean {
  if (c === undefined) return false;
  return (
    "/._-@$+".includes(c) ||
    (c >= "0" && c <= "9") ||
    (c >= "a" && c <= "z") ||
    (c >= "A" && c <= "Z")
  );
}

export function namesFile(text: string, path: string, tracked: string[]): boolean {
  const segments = path.split("/");
  const unique = segments
    .map((_, i) => segments.slice(segments.length - 1 - i).join("/"))
    .find((suffix) => tracked.filter((t) => t === suffix || t.endsWith(`/${suffix}`)).length === 1);
  if (unique === undefined) {
    throw new Error(`${path} is not one tracked file of the corpus`);
  }
  for (let at = text.indexOf(unique); at !== -1; at = text.indexOf(unique, at + 1)) {
    const end = at + unique.length;
    const next = text[end];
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
