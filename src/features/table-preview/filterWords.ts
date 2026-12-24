import type { QueryColumn } from "../../bindings/QueryColumn";
import type { Suggestions } from "../../components/SqlInput";
import type { DriverKind } from "../connections/driver";

/**
 * What a predicate is made of. A filter is one expression, so the words that
 * start or join clauses of a statement are left out.
 */
const SHARED = [
  "ALL",
  "AND",
  "ANY",
  "ARRAY",
  "BETWEEN",
  "CASE",
  "CAST",
  "CURRENT_DATE",
  "CURRENT_TIMESTAMP",
  "DISTINCT",
  "ELSE",
  "END",
  "EXISTS",
  "FALSE",
  "FROM",
  "IN",
  "INTERVAL",
  "IS",
  "LIKE",
  "NOT",
  "NULL",
  "OR",
  "SELECT",
  "SOME",
  "THEN",
  "TRUE",
  "WHEN",
  "WHERE",
];

const OWN: Record<DriverKind, string[]> = {
  postgres: ["ILIKE", "SIMILAR", "TO"],
  bigquery: ["SAFE_CAST", "STRUCT", "UNNEST"],
};

/** Until the connections are read, only what both dialects share. */
const keywordsOf = (dialect: DriverKind | undefined) =>
  dialect ? [...SHARED, ...OWN[dialect]].sort() : SHARED;

/**
 * The words a bare name may not be. PostgreSQL's are those `quote_ident`
 * quotes: its reserved, type-or-function and column-name keywords.
 */
const RESERVED: Record<DriverKind, ReadonlySet<string>> = {
  postgres: new Set(
    `ALL ANALYSE ANALYZE AND ANY ARRAY AS ASC ASYMMETRIC BOTH CASE CAST CHECK COLLATE COLUMN
    CONSTRAINT CREATE CURRENT_CATALOG CURRENT_DATE CURRENT_ROLE CURRENT_TIME CURRENT_TIMESTAMP
    CURRENT_USER DEFAULT DEFERRABLE DESC DISTINCT DO ELSE END EXCEPT FALSE FETCH FOR FOREIGN FROM
    GRANT GROUP HAVING IN INITIALLY INTERSECT INTO LATERAL LEADING LIMIT LOCALTIME LOCALTIMESTAMP
    NOT NULL OFFSET ON ONLY OR ORDER PLACING PRIMARY REFERENCES RETURNING SELECT SESSION_USER SOME
    SYMMETRIC SYSTEM_USER TABLE THEN TO TRAILING TRUE UNION UNIQUE USER USING VARIADIC WHEN WHERE
    WINDOW WITH
    AUTHORIZATION BINARY COLLATION CONCURRENTLY CROSS CURRENT_SCHEMA FREEZE FULL ILIKE INNER IS
    ISNULL JOIN LEFT LIKE NATURAL NOTNULL OUTER OVERLAPS RIGHT SIMILAR TABLESAMPLE VERBOSE
    BETWEEN BIGINT BIT BOOLEAN CHAR CHARACTER COALESCE DEC DECIMAL EXISTS EXTRACT FLOAT GREATEST
    GROUPING INOUT INT INTEGER INTERVAL JSON JSON_ARRAY JSON_ARRAYAGG JSON_EXISTS JSON_OBJECT
    JSON_OBJECTAGG JSON_QUERY JSON_SCALAR JSON_SERIALIZE JSON_TABLE JSON_VALUE LEAST MERGE_ACTION
    NATIONAL NCHAR NONE NORMALIZE NULLIF NUMERIC OUT OVERLAY POSITION PRECISION REAL ROW SETOF
    SMALLINT SUBSTRING TIME TIMESTAMP TREAT TRIM VALUES VARCHAR XMLATTRIBUTES XMLCONCAT XMLELEMENT
    XMLEXISTS XMLFOREST XMLNAMESPACES XMLPARSE XMLPI XMLROOT XMLSERIALIZE XMLTABLE`.split(/\s+/),
  ),
  bigquery: new Set(
    `ALL AND ANY ARRAY AS ASC ASSERT_ROWS_MODIFIED AT BETWEEN BY CASE CAST COLLATE CONTAINS CREATE
    CROSS CUBE CURRENT DEFAULT DEFINE DESC DISTINCT ELSE END ENUM ESCAPE EXCEPT EXCLUDE EXISTS
    EXTRACT FALSE FETCH FOLLOWING FOR FROM FULL GROUP GROUPING GROUPS HASH HAVING IF IGNORE IN INNER
    INTERSECT INTERVAL INTO IS JOIN LATERAL LEFT LIKE LIMIT LOOKUP MERGE NATURAL NEW NO NOT NULL
    NULLS OF ON OR ORDER OUTER OVER PARTITION PRECEDING PROTO QUALIFY RANGE RECURSIVE RESPECT RIGHT
    ROLLUP ROWS SELECT SET SOME STRUCT TABLESAMPLE THEN TO TREAT TRUE UNBOUNDED UNION UNNEST USING
    WHEN WHERE WINDOW WITH WITHIN`.split(/\s+/),
  ),
};

const WORD = /[\p{L}\p{N}_$]/u;

/**
 * A column whose name is not a plain lower-case word, or is a word the
 * dialect reserves, is quoted as the dialect quotes a name: written bare,
 * PostgreSQL would fold it to lower case or read it as the keyword.
 */
function quoted(name: string, dialect: DriverKind | undefined): string {
  const upper = name.toUpperCase();
  const keyword = dialect
    ? RESERVED[dialect].has(upper)
    : RESERVED.postgres.has(upper) || RESERVED.bigquery.has(upper);
  if (dialect === "bigquery") {
    return /^[A-Za-z_][A-Za-z0-9_]*$/.test(name) && !keyword
      ? name
      : `\`${name.replaceAll("\\", "\\\\").replaceAll("`", "\\`")}\``;
  }
  return /^[a-z_][a-z0-9_$]*$/.test(name) && !keyword ? name : `"${name.replaceAll('"', '""')}"`;
}

/**
 * Where the word the caret ends starts, or null where no name can be offered:
 * inside a string or a quoted name, after a dot (the filter knows no fields),
 * or in a number.
 */
function wordStart(text: string, cursor: number, dialect: DriverKind | undefined): number | null {
  let quote: string | null = null;
  let escaped = false;
  for (const char of text.slice(0, cursor)) {
    if (quote === null) {
      if (char === "'" || char === '"' || char === "`") quote = char;
    } else if (escaped) {
      escaped = false;
    } else if (char === "\\" && dialect === "bigquery") {
      // GoogleSQL escapes a quote inside a string with a backslash.
      escaped = true;
    } else if (char === quote) {
      // A doubled quote closes and reopens, which comes to the same.
      quote = null;
    }
  }
  if (quote !== null) return null;

  let start = cursor;
  while (start > 0 && WORD.test(text[start - 1] ?? "")) start -= 1;
  if (text[start - 1] === ".") return null;
  if (/^\p{N}/u.test(text.slice(start, cursor))) return null;
  return start;
}

/**
 * The table's columns, then the keywords, that begin with the word the caret
 * ends. With nothing typed only an explicit ask (`explicit`) offers anything,
 * and a word already written out in full is not offered again.
 */
export function filterSuggestions(
  text: string,
  cursor: number,
  explicit: boolean,
  columns: readonly QueryColumn[],
  dialect: DriverKind | undefined,
): Suggestions | null {
  const start = wordStart(text, cursor, dialect);
  if (start === null) return null;
  const typed = text.slice(start, cursor).toLowerCase();
  if (typed === "" && !explicit) return null;
  const keywords = keywordsOf(dialect);

  const fits = (label: string) => {
    const lower = label.toLowerCase();
    return lower.startsWith(typed) && lower !== typed;
  };
  const options = [
    ...columns
      .filter((column) => fits(column.name))
      .map((column) => ({
        label: column.name,
        insert: quoted(column.name, dialect),
        detail: column.type_name,
      })),
    ...keywords
      .filter(fits)
      .map((keyword) => ({ label: keyword, insert: keyword, detail: "keyword" })),
  ];
  const whole =
    typed !== "" &&
    (columns.some((column) => column.name.toLowerCase() === typed) ||
      keywords.some((keyword) => keyword.toLowerCase() === typed));
  return options.length === 0 ? null : { start, options, whole };
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;

  const column = (name: string, type_name = "text"): QueryColumn => ({
    name,
    type_name,
    instant: false,
  });
  const columns = [column("id", "int8"), column("name"), column("note"), column("Nickname")];
  const labels = (text: string, explicit = false, dialect: DriverKind = "postgres") =>
    filterSuggestions(text, text.length, explicit, columns, dialect)?.options.map(
      (option) => option.label,
    ) ?? null;

  describe("filterSuggestions", () => {
    it("offers the columns, then the keywords, that start with the word typed", () => {
      expect(labels("n")).toEqual(["name", "note", "Nickname", "NOT", "NULL"]);
      expect(labels("id = 1 a")).toEqual(["ALL", "AND", "ANY", "ARRAY"]);
    });

    it("replaces the word from where it starts, whatever its case", () => {
      const suggestions = filterSuggestions("id > 0 AND NA", 13, false, columns, "postgres");
      expect(suggestions?.start).toBe(11);
      expect(suggestions?.options.map((option) => option.label)).toEqual(["name"]);
    });

    it("offers each dialect's own words", () => {
      expect(labels("il")).toEqual(["ILIKE"]);
      expect(labels("il", false, "bigquery")).toBeNull();
      expect(labels("unn", false, "bigquery")).toEqual(["UNNEST"]);
    });

    it("offers nothing until a word is begun, unless asked", () => {
      expect(labels("")).toBeNull();
      expect(labels("id = 1 ")).toBeNull();
      expect(labels("id = 1 ", true)).toContain("note");
    });

    it("does not offer a word already written out, and says when it is", () => {
      expect(labels("name")).toBeNull();
      expect(labels("not")).toEqual(["note"]);
      expect(filterSuggestions("not", 3, false, columns, "postgres")?.whole).toBe(true);
      expect(filterSuggestions("no", 2, false, columns, "postgres")?.whole).toBe(false);
    });

    it("reads only up to the caret, and says where the word there starts", () => {
      const at = (text: string, cursor: number) =>
        filterSuggestions(text, cursor, false, columns, "postgres");
      expect(at("id = 1 AND no = 'x", 13)).toMatchObject({ start: 11, whole: false });
      expect(at("no", 2)?.start).toBe(0);
      const numbered = [column("1st")];
      expect(filterSuggestions("id = 1", 6, false, numbered, "postgres")).toBeNull();
      // PostgreSQL's strings keep a backslash as it is, so this one has closed.
      expect(at("name = '\\' AND no", 17)?.start).toBe(15);
    });

    it("knows a column written out in full, whatever its case", () => {
      const more = [...columns, column("name_full")];
      expect(filterSuggestions("NAME", 4, false, more, "postgres")?.whole).toBe(true);
    });

    it("quotes what either dialect reserves while the driver is not known", () => {
      const insert = (name: string) =>
        filterSuggestions("", 0, true, [column(name)], undefined)?.options[0]?.insert;
      expect(insert("note")).toBe("note");
      expect(insert("user")).toBe('"user"');
      expect(insert("hash")).toBe('"hash"');
    });

    it("offers nothing inside a string, a quoted name, a number or after a dot", () => {
      expect(labels("name = 'n")).toBeNull();
      expect(labels('"n')).toBeNull();
      expect(labels("`n", false, "bigquery")).toBeNull();
      expect(labels("id = 1e")).toBeNull();
      expect(labels("t.n")).toBeNull();
      expect(labels("name = 'it''s' AND n")).toContain("note");
      expect(labels("name = 'it\\'s' AND n", false, "bigquery")).toContain("note");
    });

    it("quotes a name the dialect would otherwise misread", () => {
      const insert = (name: string, dialect: DriverKind) =>
        filterSuggestions("", 0, true, [column(name)], dialect)?.options[0]?.insert;
      expect(insert("note", "postgres")).toBe("note");
      expect(insert("Nickname", "postgres")).toBe('"Nickname"');
      expect(insert('say "hi"', "postgres")).toBe('"say ""hi"""');
      expect(insert("end", "postgres")).toBe('"end"');
      expect(insert("order", "postgres")).toBe('"order"');
      expect(insert("user", "postgres")).toBe('"user"');
      expect(insert("group", "bigquery")).toBe("`group`");
      expect(insert("Nickname", "bigquery")).toBe("Nickname");
      expect(insert("first name", "bigquery")).toBe("`first name`");
      expect(insert("a`b\\c", "bigquery")).toBe("`a\\`b\\\\c`");
    });
  });
}
