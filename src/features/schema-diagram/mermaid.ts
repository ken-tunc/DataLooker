import type { SchemaDiagram } from "../../bindings/SchemaDiagram";
import { fromOf, idOf, toOf } from "./diagram";

/**
 * The diagram as Mermaid's `erDiagram`, which GitHub and most wikis draw. A
 * table is named with its schema only where the diagram holds more than one.
 *
 * Mermaid has no escape for a quote inside a quoted name and refuses a percent
 * sign or a backslash there, and takes neither a space nor a comma in a
 * column's name or type, nor a letter or digit between ASCII and `À`, such as
 * the `²` of `area_m²`, so those are written as an apostrophe or an underscore.
 */
export function toMermaid(diagram: SchemaDiagram): string {
  const several = new Set(diagram.tables.map(({ schema }) => schema)).size > 1;
  const names = new Map(
    diagram.tables.map((table) => [
      idOf(table),
      quoted(several ? `${table.schema}.${table.name}` : table.name),
    ]),
  );
  const foreign = new Set(
    diagram.foreign_keys.flatMap((key) =>
      key.from_columns.map((column) => JSON.stringify([fromOf(key), column])),
    ),
  );

  const tables = diagram.tables.map((table) => {
    const columns = table.columns.map((column) => {
      const marks = [
        column.primary_key && "PK",
        foreign.has(JSON.stringify([idOf(table), column.name])) && "FK",
      ].filter(Boolean);
      return ["       ", word(column.data_type), word(column.name), marks.join(", ")]
        .join(" ")
        .trimEnd();
    });
    const name = names.get(idOf(table));
    return columns.length === 0 ? `    ${name}` : `    ${name} {\n${columns.join("\n")}\n    }`;
  });
  const keys = diagram.foreign_keys.map((key) => {
    const one = key.optional ? "|o" : "||";
    const many = key.one_to_one ? "o|" : "o{";
    return `    ${names.get(toOf(key))} ${one}--${many} ${names.get(fromOf(key))} : ${quoted(key.name)}`;
  });
  return `${["erDiagram", ...tables, ...keys].join("\n")}\n`;
}

const quoted = (text: string) => `"${text.replaceAll('"', "'").replaceAll(/[%\\\r\n]/g, "_")}"`;

function word(text: string): string {
  const kept = text.replaceAll(/(?:[^\p{L}\p{N}_()[\]-]|[\u0080-\u00bf])+/gu, "_");
  // A column named `pk` would be read as the mark, in either case.
  const mark = /^(pk|fk|uk)(?![\p{L}\p{N}_])/iu;
  return /^[\p{L}_]/u.test(kept) && !mark.test(kept) ? kept : `_${kept}`;
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;

  const column = (name: string, data_type: string, primary_key = false) => ({
    name,
    data_type,
    nullable: false,
    primary_key,
  });
  const key = {
    name: "ordered_by",
    from_schema: "shop",
    from_table: "orders",
    from_columns: ["customer id"],
    to_schema: "shop",
    to_table: "customers",
    to_columns: ["id"],
    optional: false,
    one_to_one: false,
    temporal: false,
  };
  const diagram: SchemaDiagram = {
    tables: [
      { schema: "shop", name: "customers", columns: [column("id", "bigint", true)] },
      {
        schema: "shop",
        name: "orders",
        columns: [
          column("id", "bigint", true),
          column("customer id", "bigint"),
          column("total", "numeric(10,2)"),
          column("2nd", "timestamp with time zone"),
        ],
      },
    ],
    foreign_keys: [key],
  };

  describe("toMermaid", () => {
    it("writes the tables, their keys and what joins them", () => {
      expect(toMermaid(diagram)).toBe(`erDiagram
    "customers" {
        bigint id PK
    }
    "orders" {
        bigint id PK
        bigint customer_id FK
        numeric(10_2) total
        timestamp_with_time_zone _2nd
    }
    "customers" ||--o{ "orders" : "ordered_by"
`);
    });

    it("says how many of each a key joins", () => {
      const joined = (over: Partial<typeof key>) =>
        toMermaid({ ...diagram, foreign_keys: [{ ...key, ...over }] })
          .split("\n")
          .at(-2);
      expect(joined({ optional: true })).toContain('"customers" |o--o{ "orders"');
      expect(joined({ one_to_one: true })).toContain('"customers" ||--o| "orders"');
    });

    it("does not write a column whose name Mermaid reads as a mark", () => {
      const named = { schema: "shop", name: "50%", columns: [column("pk", "bigint", true)] };
      const text = toMermaid({ tables: [named], foreign_keys: [] });
      expect(text).toContain('"50_" {');
      expect(text).toContain("bigint _pk PK");
    });

    it("writes the letters and digits Mermaid does not take as an underscore", () => {
      const columns = [column("area_m²", "real"), column("µg", "real"), column("größe", "real")];
      const text = toMermaid({
        tables: [{ schema: "shop", name: "plots", columns }],
        foreign_keys: [],
      });
      expect(text).toContain("real area_m_\n        real _g\n        real größe\n");
    });

    it("names the schema where there is more than one", () => {
      const other = { schema: "crm", name: 'the "big" one', columns: [] };
      expect(toMermaid({ tables: [...diagram.tables, other], foreign_keys: [] })).toContain(
        `    "crm.the 'big' one"\n`,
      );
      expect(toMermaid({ tables: [...diagram.tables, other], foreign_keys: [] })).toContain(
        '"shop.orders" {',
      );
    });
  });
}
