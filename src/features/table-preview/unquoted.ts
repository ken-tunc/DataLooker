import type { DriverKind } from "../connections/driver";

/**
 * The text without its strings and quoted names, whose contents are not SQL,
 * and whether it ends inside one.
 */
export function unquoted(
  text: string,
  dialect: DriverKind | undefined,
): { code: string; open: boolean } {
  let code = "";
  let quote: string | null = null;
  let escapes = false;
  let escaped = false;
  for (const char of text) {
    if (quote === null) {
      if (char === "'" || char === '"' || char === "`") {
        quote = char;
        // GoogleSQL escapes a quote with a backslash, PostgreSQL only in E'…'.
        escapes = dialect === "bigquery" || (char === "'" && /(^|[^\p{L}\p{N}_$])e$/iu.test(code));
      } else code += char;
    } else if (escaped) {
      escaped = false;
    } else if (char === "\\" && escapes) {
      escaped = true;
    } else if (char === quote) {
      // A doubled quote closes and reopens, which comes to the same.
      quote = null;
    }
  }
  return { code, open: quote !== null };
}
