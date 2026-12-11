/**
 * The identifier an action or case module exports, from its file name: `type-check` is
 * `typeCheck`. The registry, each runner and the case list import the module under this name, so
 * the generator and its render step derive it in one place.
 */
export function identifier(file: string): string {
  return file
    .split("-")
    .filter((word) => word.length > 0)
    .map((word, index) =>
      index === 0
        ? `${word.charAt(0).toLowerCase()}${word.slice(1)}`
        : `${word.charAt(0).toUpperCase()}${word.slice(1)}`,
    )
    .join("");
}
