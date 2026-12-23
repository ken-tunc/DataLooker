import type { SchemaTree } from "../../bindings/SchemaTree";

/** What `YYYY`, `YYYYMM` and `YYYYMMDD` stand for, the parts joined by `_`, `-` or nothing. */
const YEAR = "[1-9]\\d{3}";
const MONTH = "(?:0[1-9]|1[0-2])";
const DAY = "(?:0[1-9]|[12]\\d|3[01])";

/**
 * A run of `*` is one, since each would multiply the ways a long name can fail
 * to match. `MM` and `DD` are a date only after `YYYY`, so `COMMENTS` is not.
 */
const TOKEN = /\*+|YYYY(?:([-_]?)MM(?:([-_]?)DD)?)?|[^]/gu;

function compile(pattern: string): RegExp {
  const source = pattern.replace(
    TOKEN,
    (token, beforeMonth: string | undefined, beforeDay: string | undefined) => {
      if (token.startsWith("*")) return ".*";
      if (token === "?") return ".";
      if (token.startsWith("YYYY")) {
        const month = beforeMonth === undefined ? "" : beforeMonth + MONTH;
        const day = beforeDay === undefined ? "" : beforeDay + DAY;
        return YEAR + month + day;
      }
      return token.replace(/[\\^$.+()[\]{}|/]/, "\\$&");
    },
  );
  return new RegExp(`^${source}$`, "isu");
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
}
