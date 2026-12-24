import type { QueryColumn } from "../../bindings/QueryColumn";
import { formatCell } from "./cell";

/**
 * Rows as the grid shows them, under the columns they were taken from.
 * `typed` marks a cell holding text the reader typed and has not saved.
 */
export type Block = { columns: QueryColumn[]; rows: unknown[][]; typed?: boolean[][] };

/**
 * The shape a spreadsheet reads when it is pasted. A field is quoted only if
 * it holds a tab or a line break, or starts with a quote: a quote further in
 * is read as itself, so a document pastes as it reads. NULL is an empty
 * field, since a spreadsheet has no other way to hold one.
 */
export function toTsv({ columns, rows }: Block, headers: boolean): string {
  const lines = rows.map((row) => row.map((cell) => delimited(cell, "\t")).join("\t"));
  if (headers) lines.unshift(columns.map((column) => delimited(column.name, "\t")).join("\t"));
  return lines.join("\n");
}

/** RFC 4180, with a header. NULL is an empty field, as it is in TSV. */
export function toCsv({ columns, rows }: Block): string {
  return [columns.map((column) => column.name), ...rows]
    .map((row) => row.map((cell) => delimited(cell, ",")).join(","))
    .join("\n");
}

function delimited(cell: unknown, separator: string): string {
  if (cell === null) return "";
  const text = formatCell(cell);
  const quote = separator === "\t" ? text.startsWith('"') : text.includes('"');
  return quote || text.includes(separator) || /[\r\n]/.test(text)
    ? `"${text.replaceAll('"', '""')}"`
    : text;
}

/** For a message or a document: the cells as the grid writes them, NULL included. */
export function toMarkdown({ columns, rows }: Block): string {
  const line = (cells: string[]) => `| ${cells.join(" | ")} |`;
  const escape = (text: string) => text.replaceAll("|", "\\|").replaceAll(/\r?\n/g, "<br>");
  return [
    line(columns.map((column) => escape(column.name))),
    line(columns.map(() => "---")),
    ...rows.map((row) => line(row.map((cell) => escape(formatCell(cell))))),
  ].join("\n");
}

/**
 * An object per row, each cell the JSON it crossed as: an integer JavaScript
 * would round stays a string. Two columns of one name would be one key, so a
 * later one is numbered.
 */
export function toJson({ columns, rows }: Block): string {
  const keys: string[] = [];
  for (const { name } of columns) {
    let key = name;
    for (let n = 2; keys.includes(key); n += 1) key = `${name}_${n}`;
    keys.push(key);
  }
  const objects = rows.map((row) => Object.fromEntries(keys.map((key, i) => [key, row[i]])));
  return JSON.stringify(objects, null, 2);
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  const column = (name: string, type_name = "TEXT"): QueryColumn => ({
    name,
    type_name,
    instant: false,
  });

  describe("toTsv", () => {
    it("quotes only a field a spreadsheet would split", () => {
      const block = {
        columns: [column("a"), column("b")],
        rows: [
          ["plain", 'say "hi"'],
          ["two\nlines", "tab\there"],
          ['"quoted"', ""],
        ],
      };
      expect(toTsv(block, false)).toBe(
        'plain\tsay "hi"\n"two\nlines"\t"tab\there"\n"""quoted"""\t',
      );
    });

    it("leaves NULL empty and writes a document as JSON", () => {
      const block = { columns: [column("a"), column("b")], rows: [[null, { k: [1] }]] };
      expect(toTsv(block, true)).toBe('a\tb\n\t{"k":[1]}');
    });
  });

  describe("toCsv", () => {
    it("heads the rows with the column names and quotes a comma", () => {
      const block = {
        columns: [column("id", "INT4"), column("name")],
        rows: [
          [1, "Lovelace, Ada"],
          [2, null],
          [3, 'say "hi"'],
        ],
      };
      expect(toCsv(block)).toBe('id,name\n1,"Lovelace, Ada"\n2,\n3,"say ""hi"""');
    });
  });

  describe("toMarkdown", () => {
    it("escapes what would break the table, and shows NULL", () => {
      const block = { columns: [column("a|b")], rows: [["x|y"], ["one\ntwo"], [null]] };
      expect(toMarkdown(block)).toBe("| a\\|b |\n| --- |\n| x\\|y |\n| one<br>two |\n| NULL |");
    });
  });

  describe("toJson", () => {
    it("keeps each cell as it crossed, and numbers a repeated name", () => {
      const block = {
        columns: [column("id", "INT8"), column("id", "INT8"), column("doc", "JSONB")],
        rows: [["9007199254740993", 1, { a: null }]],
      };
      expect(JSON.parse(toJson(block))).toEqual([
        { id: "9007199254740993", id_2: 1, doc: { a: null } },
      ]);
    });
  });

  describe("toCsv and toTsv, for any cells", () => {
    /** As RFC 4180 has a reader take a file apart. */
    function parse(text: string, separator: string): string[][] {
      const rows: string[][] = [[]];
      let field = "";
      let at = 0;
      while (at <= text.length) {
        const char = text[at];
        if (field === "" && char === '"') {
          for (at += 1; text[at] !== '"' || text[at + 1] === '"'; at += 1) {
            field += text[at];
            if (text[at] === '"') at += 1;
          }
          at += 1;
        } else if (char === separator || char === "\n" || char === undefined) {
          rows.at(-1)?.push(field);
          if (char === "\n") rows.push([]);
          field = "";
          at += 1;
        } else {
          field += char;
          at += 1;
        }
      }
      return rows;
    }

    const cell = fc.string({ unit: fc.constantFrom("a", '"', ",", "\t", "\n", "\r", " ", "é") });
    const rows = fc.array(fc.tuple(cell, cell), { maxLength: 4 });

    it("reads back as the cells that were copied", async () => {
      await fc.assert(
        fc.property(rows, (cells) => {
          const block = { columns: [column("a"), column('b "c"')], rows: cells };
          const expected = [["a", 'b "c"'], ...cells];
          expect(parse(toCsv(block), ",")).toEqual(expected);
          expect(parse(toTsv(block, true), "\t")).toEqual(expected);
        }),
      );
    });
  });

  describe("toJson, for any names", () => {
    it("keeps every column under a name of its own", async () => {
      const name = fc.constantFrom("id", "id_2", "id_3", "n");
      await fc.assert(
        fc.property(fc.array(name, { maxLength: 6 }), (names) => {
          const row = names.map((_, at) => at);
          const [object] = JSON.parse(
            toJson({ columns: names.map((n) => column(n)), rows: [row] }),
          ) as [Record<string, number>];
          expect(new Set(Object.values(object))).toEqual(new Set(row));
        }),
      );
    });
  });
}
