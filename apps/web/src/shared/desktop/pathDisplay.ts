/**
 * Strips Windows extended-length verbatim path prefixes (`\\?\` and `\\?\UNC\`)
 * from user-facing strings such as file paths and backend error messages.
 */
export function stripVerbatimPaths(text: string): string {
  return text.replace(/\\\\\?\\UNC\\/gu, '\\\\').replace(/\\\\\?\\/gu, '');
}
