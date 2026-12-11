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
