import type { SchemaTree } from "../../bindings/SchemaTree";

/** What `YYYY`, `YYYYMM` and `YYYYMMDD` stand for, the parts joined by `_`, `-` or nothing. */
const YEAR = "[1-9]\\d{3}";
const MONTH = "(?:0[1-9]|1[0-2])";
const DAY = "(?:0[1-9]|[12]\\d|3[01])";

/** `MM` and `DD` are a date only after `YYYY`, so `COMMENTS` is not. */
const TOKEN = /YYYY(?:([-_]?)MM(?:([-_]?)DD)?)?|[^]/gu;

/** A pattern without its `*`s, as a regular expression that matches one fixed length. */
function segment(text: string): string {
  return text.replace(
    TOKEN,
    (token, beforeMonth: string | undefined, beforeDay: string | undefined) => {
      if (token === "?") return ".";
      if (token.startsWith("YYYY")) {
        const month = beforeMonth === undefined ? "" : beforeMonth + MONTH;
        const day = beforeDay === undefined ? "" : beforeDay + DAY;
        return YEAR + month + day;
      }
      return token.replace(/[\\^$.+()[\]{}|/]/, "\\$&");
    },
  );
}

/**
 * Each part between two `*`s is taken where it is first found and not looked
 * for again: a lookahead is never backtracked into. Every part has one length,
 * so no later place could do better, and trying them all would freeze the
 * window on a pattern with many `*`s.
 */
function compile(pattern: string): RegExp {
  const [first = "", ...rest] = pattern.split(/\*+/).map(segment);
  const last = rest.pop();
  const middle = rest.map((part, at) => `(?=(?<p${at}>.*?${part}))\\k<p${at}>`).join("");
  return new RegExp(`^${first}${middle}${last === undefined ? "" : `.*${last}`}$`, "isu");
}

/**
 * The tree without the tables `patterns` names, one a line, and how many those
 * are. A pattern with a period is held against `schema.table`, any other
 * against the table's name alone.
 *
 * A schema left with nothing goes with its tables; one that was empty to begin
 * with stays, since nobody asked for it to go.
 */
export function hideTables(
  tree: SchemaTree,
  patterns: string,
): { tree: SchemaTree; hidden: number } {
  const tests = patterns
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "")
    .map((line) => ({ qualified: line.includes("."), regex: compile(line) }));
  if (tests.length === 0) return { tree, hidden: 0 };

  let hidden = 0;
  const schemas = tree.schemas.flatMap((schema) => {
    const tables = schema.tables.filter(
      ({ name }) =>
        !tests.some(({ qualified, regex }) =>
          regex.test(qualified ? `${schema.name}.${name}` : name),
        ),
    );
    const gone = schema.tables.length - tables.length;
    if (gone === 0) return [schema];
    hidden += gone;
    const left =
      tables.length + schema.routines.length + schema.sequences.length + schema.types.length;
    return left === 0 ? [] : [{ ...schema, tables }];
  });
  return { tree: { ...tree, schemas }, hidden };
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  const schema = (name: string, ...tables: string[]): SchemaTree["schemas"][number] => ({
    name,
    routines: [],
    sequences: [],
    types: [],
    tables: tables.map((table) => ({ name: table, kind: "table", comment: null })),
  });
  const left = (patterns: string, ...tables: string[]) =>
    hideTables({ schemas: [schema("shop", ...tables)] }, patterns).tree.schemas.flatMap((shop) =>
      shop.tables.map((table) => table.name),
    );

  describe("hideTables", () => {
    it("hides tables named after a day, and not after another number", () => {
      const names = ["events_20250131", "events", "events_20251301", "events_12345678x", "a_123"];
      expect(left("*_YYYYMMDD", ...names)).toEqual(names.slice(1));
    });

    it("reads a month, a year and a date with its parts apart", () => {
      const names = ["a_202501", "a_2025", "a_2025_01_31", "a_2025-01-31", "a_20250131"];
      expect(left("*_YYYYMM", ...names)).toEqual(names.slice(1));
      expect(left("*_YYYY", ...names)).toEqual(names.filter((name) => name !== "a_2025"));
      expect(left("*_YYYY_MM_DD\n*_YYYY-MM-DD", ...names)).toEqual([
        "a_202501",
        "a_2025",
        "a_20250131",
      ]);
    });

    it("matches the whole name, whatever the case", () => {
      expect(left("tmp_*", "TMP_x", "my_tmp_x")).toEqual(["my_tmp_x"]);
      expect(left("COMMENTS", "comments", "co01ents")).toEqual(["co01ents"]);
      expect(left("log?", "log1", "log", "log12")).toEqual(["log", "log12"]);
    });

    it("finds a part that repeats, and gives up at once on a name that has none", () => {
      expect(left("*ab*ab", "abab", "ab", "abxabxab", "ababx")).toEqual(["ab", "ababx"]);
      expect(left("*1*2*", "x1y2z", "x2y1z")).toEqual(["x2y1z"]);
      const started = performance.now();
      expect(left("*?*?*?*?*?*?*?*?*_tmp", "a_".repeat(31))).toEqual(["a_".repeat(31)]);
      expect(performance.now() - started).toBeLessThan(1_000);
    });

    it("takes everything else in a pattern as it is written", () => {
      expect(left("a+b(1)$[x]", "a+b(1)$[x]", "aab1x")).toEqual(["aab1x"]);
      expect(left("日本-*", "日本-1", "日本1")).toEqual(["日本1"]);
    });

    it("skips blank lines, and hides nothing without a pattern", () => {
      expect(left(" \n\n", "orders", "")).toEqual(["orders", ""]);
      expect(left("\n  orders  \n", "orders", "people")).toEqual(["people"]);
    });

    it("holds a pattern with a period against the schema too", () => {
      const tree = { schemas: [schema("shop", "orders"), schema("old", "orders", "people")] };
      const result = hideTables(tree, "old.o*");
      expect(result.tree.schemas).toEqual([schema("shop", "orders"), schema("old", "people")]);
      expect(result.hidden).toBe(1);
    });

    it("drops a schema it emptied, but not one that was empty or holds more", () => {
      const sequence = { name: "ids", last_value: null, owned_by: null, comment: null };
      const tree = {
        schemas: [
          schema("old", "a", "b"),
          schema("empty"),
          { ...schema("kept", "a"), sequences: [sequence] },
        ],
      };
      const result = hideTables(tree, "*");
      expect(result.tree.schemas.map(({ name }) => name)).toEqual(["empty", "kept"]);
      expect(result.hidden).toBe(3);
    });
  });

  describe("hideTables, for any pattern", () => {
    /** The same question answered the slow way, by trying every place a `*` could end. */
    function matches(pattern: string, name: string): boolean {
      if (pattern === "") return name === "";
      if (pattern[0] === "*") {
        return matches(pattern.slice(1), name) || (name !== "" && matches(pattern, name.slice(1)));
      }
      const fits = name !== "" && (pattern[0] === "?" || pattern[0] === name[0]);
      return fits && matches(pattern.slice(1), name.slice(1));
    }

    it("hides what the pattern matches and nothing else", async () => {
      const pattern = fc.string({
        unit: fc.constantFrom("a", "b", "*", "?", "+", "$"),
        minLength: 1,
        maxLength: 8,
      });
      const name = fc.string({ unit: fc.constantFrom("a", "b", "+", "$"), maxLength: 8 });
      await fc.assert(
        fc.property(pattern, name, (written, table) => {
          expect(left(written, table)).toEqual(matches(written, table) ? [] : [table]);
        }),
        { numRuns: 1_000 },
      );
    });

    it("keeps a schema that holds anything besides the tables it hid", () => {
      const comment = null;
      const others: Partial<SchemaTree["schemas"][number]>[] = [
        { routines: [{ name: "f", kind: "function", arguments: "", comment }] },
        { sequences: [{ name: "ids", last_value: null, owned_by: null, comment }] },
        { types: [{ name: "mood", kind: "enum", labels: [], attributes: [], comment }] },
      ] as Partial<SchemaTree["schemas"][number]>[];
      for (const other of others) {
        const tree = { schemas: [{ ...schema("kept", "a"), ...other }] };
        expect(hideTables(tree, "*").tree.schemas.map(({ name }) => name)).toEqual(["kept"]);
      }
    });
  });
}
