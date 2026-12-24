import type { Edit } from "../../components/SqlInput";
import type { DriverKind } from "../connections/driver";
import { unquoted } from "./unquoted";

const PAIRS = [
  { opener: "(", closer: ")" },
  { opener: "[", closer: "]" },
];

type Pair = (typeof PAIRS)[number];

/** How many openers of the pair nothing closes. */
function unclosed(text: string, { opener, closer }: Pair, dialect: DriverKind | undefined): number {
  let depth = 0;
  for (const char of unquoted(text, dialect).code) {
    if (char === opener) depth += 1;
    else if (char === closer && depth > 0) depth -= 1;
  }
  return depth;
}

/**
 * What a key does to the brackets around the caret, or null where it does only
 * what it always does: an opener brings its closer, a closer moves past the
 * one already there, and Backspace takes an empty pair together.
 *
 * Which closers were brought is not remembered. Whether a bracket is missing is
 * read from the text, so a closer the reader wrote or pasted counts the same.
 */
export function bracketEdit(
  text: string,
  cursor: number,
  key: string,
  dialect: DriverKind | undefined,
): Edit | null {
  const before = text.slice(0, cursor);
  const after = text.slice(cursor);
  if (unquoted(before, dialect).open) return null;

  if (key === "Backspace") {
    return PAIRS.some(({ opener, closer }) => before.endsWith(opener) && after.startsWith(closer))
      ? { from: cursor - 1, to: cursor + 1, insert: "", cursor: cursor - 1 }
      : null;
  }

  const pair = PAIRS.find(({ opener, closer }) => key === opener || key === closer);
  if (!pair) return null;
  const now = unclosed(text, pair, dialect);
  const typed = unclosed(before + key + after, pair, dialect);

  if (key === pair.opener) {
    // Before a word, the bracket is being put around what is already there.
    return typed > now && /^($|[\s)\],])/.test(after)
      ? { from: cursor, to: cursor, insert: pair.opener + pair.closer, cursor: cursor + 1 }
      : null;
  }
  return typed === now && after.startsWith(pair.closer)
    ? { from: cursor, to: cursor, insert: "", cursor: cursor + 1 }
    : null;
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  /** Presses the keys where `|` stands, and shows where the caret ends up. */
  const press = (marked: string, keys: string[], dialect: DriverKind = "postgres") => {
    let cursor = marked.indexOf("|");
    let text = marked.replace("|", "");
    for (const key of keys) {
      const plain =
        key === "Backspace"
          ? {
              from: Math.max(cursor - 1, 0),
              to: cursor,
              insert: "",
              cursor: Math.max(cursor - 1, 0),
            }
          : { from: cursor, to: cursor, insert: key, cursor: cursor + key.length };
      const edit = bracketEdit(text, cursor, key, dialect) ?? plain;
      text = text.slice(0, edit.from) + edit.insert + text.slice(edit.to);
      cursor = edit.cursor;
    }
    return `${text.slice(0, cursor)}|${text.slice(cursor)}`;
  };

  describe("bracketEdit", () => {
    it("closes a bracket as it is opened", () => {
      expect(press("id IN |", ["("])).toBe("id IN (|)");
      expect(press("tags = ARRAY|", ["["])).toBe("tags = ARRAY[|]");
      expect(press("(|)", ["("])).toBe("((|))");
      expect(press("(a, | ", ["("])).toBe("(a, (|) ");
    });

    it("leaves a bracket open before a word, or where its closer is waiting", () => {
      expect(press("|id = 1", ["("])).toBe("(|id = 1");
      expect(press("|'a' = name", ["("])).toBe("(|'a' = name");
      expect(press("id IN | )", ["("])).toBe("id IN (| )");
    });

    it("moves past a closer already there, unless one is missing", () => {
      expect(press("(1|)", [")"])).toBe("(1)|");
      expect(press("((1|)", [")"])).toBe("((1)|)");
      expect(press("(a[1|)", ["]"])).toBe("(a[1]|)");
    });

    it("takes an empty pair back with one Backspace", () => {
      expect(press("id IN (|)", ["Backspace"])).toBe("id IN |");
      expect(press("(1|)", ["Backspace"])).toBe("(|)");
      expect(press("(|]", ["Backspace"])).toBe("|]");
    });

    it("leaves brackets inside a string or a quoted name alone", () => {
      expect(press("name = '|", ["("])).toBe("name = '(|");
      expect(press("name = '(|)'", [")"])).toBe("name = '()|)'");
      expect(press("name = '(|)'", ["Backspace"])).toBe("name = '|)'");
      expect(press("(name = '(' |)", [")"])).toBe("(name = '(' )|");
      expect(press("name = '\\'|", ["("], "bigquery")).toBe("name = '\\'(|");
      expect(press("name = E'it\\'s |'", ["("])).toBe("name = E'it\\'s (|'");
      expect(press("name = '\\'|", ["("])).toBe("name = '\\'(|)");
    });

    it("leaves any well-formed text as it was typed", async () => {
      const { nested } = fc.letrec<{ nested: string; part: string }>((tie) => ({
        nested: fc.array(tie("part"), { maxLength: 4 }).map((parts) => parts.join("")),
        part: fc.oneof(
          { depthSize: "small", withCrossShrink: true },
          fc.constantFrom("id", " ", ", ", "'a'", "')'", "'(['", '"]"', "'it''s ('"),
          tie("nested").map((inner) => `(${inner})`),
          tie("nested").map((inner) => `[${inner}]`),
        ),
      }));
      await fc.assert(
        fc.property(nested, (text) => {
          expect(press("|", text.split(""))).toBe(`${text}|`);
        }),
      );
    });

    it("takes back with Backspace whatever an opener brought", async () => {
      const text = fc.string({ unit: fc.constantFrom("(", ")", "[", "]", "'", "a", " ") });
      const closed = fc
        .tuple(text, text, fc.constantFrom("(", "["))
        .filter(
          ([before, after, opener]) =>
            bracketEdit(before + after, before.length, opener, "postgres") !== null,
        );
      await fc.assert(
        fc.property(closed, ([before, after, opener]) => {
          const marked = `${before}|${after}`;
          expect(press(marked, [opener, "Backspace"])).toBe(marked);
        }),
      );
    });
  });
}
