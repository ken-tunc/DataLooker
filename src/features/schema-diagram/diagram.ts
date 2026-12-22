import type { DiagramTable } from "../../bindings/DiagramTable";
import type { ForeignKey } from "../../bindings/ForeignKey";
import type { SchemaDiagram } from "../../bindings/SchemaDiagram";

/** Two schemas can hold a table of one name, and a name can hold a period. */
export const tableId = (schema: string, table: string) => JSON.stringify([schema, table]);

export const idOf = (table: DiagramTable) => tableId(table.schema, table.name);
export const fromOf = (key: ForeignKey) => tableId(key.from_schema, key.from_table);
export const toOf = (key: ForeignKey) => tableId(key.to_schema, key.to_table);

export type Shows = {
  /** Only the columns a table is known or joined by. */
  keysOnly: boolean;
  /** The tables no foreign key joins to another. */
  unrelated: boolean;
};

/** The columns either end of a foreign key names, by table. */
export function keyedColumns(diagram: SchemaDiagram): Map<string, Set<string>> {
  const keyed = new Map<string, Set<string>>();
  const add = (id: string, columns: string[]) => {
    const known = keyed.get(id) ?? new Set();
    for (const column of columns) known.add(column);
    keyed.set(id, known);
  };
  for (const key of diagram.foreign_keys) {
    add(fromOf(key), key.from_columns);
    add(toOf(key), key.to_columns);
  }
  return keyed;
}

export function narrowed(diagram: SchemaDiagram, shows: Shows): SchemaDiagram {
  const keyed = keyedColumns(diagram);
  return {
    foreign_keys: diagram.foreign_keys,
    tables: diagram.tables
      .filter((table) => shows.unrelated || keyed.has(idOf(table)))
      .map((table) =>
        shows.keysOnly
          ? {
              ...table,
              columns: table.columns.filter(
                (column) => column.primary_key || keyed.get(idOf(table))?.has(column.name),
              ),
            }
          : table,
      ),
  };
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;

  const column = (name: string, primary_key = false) => ({
    name,
    data_type: "integer",
    nullable: false,
    primary_key,
  });
  const diagram: SchemaDiagram = {
    tables: [
      { schema: "shop", name: "customers", columns: [column("id", true), column("code")] },
      { schema: "shop", name: "logs", columns: [column("id", true), column("line")] },
      {
        schema: "shop",
        name: "orders",
        columns: [column("id", true), column("customer"), column("note")],
      },
    ],
    foreign_keys: [
      {
        name: "ordered_by",
        from_schema: "shop",
        from_table: "orders",
        from_columns: ["customer"],
        to_schema: "shop",
        to_table: "customers",
        to_columns: ["code"],
        optional: false,
        one_to_one: false,
        temporal: false,
      },
    ],
  };
  const shown = (shows: Shows) =>
    narrowed(diagram, shows).tables.map(
      (table) => `${table.name}: ${table.columns.map(({ name }) => name).join(" ")}`,
    );

  describe("narrowed", () => {
    it("keeps the primary key and both ends of a foreign key", () => {
      expect(shown({ keysOnly: true, unrelated: true })).toEqual([
        "customers: id code",
        "logs: id",
        "orders: id customer",
      ]);
    });

    it("leaves out the tables nothing is joined to", () => {
      expect(shown({ keysOnly: false, unrelated: false })).toEqual([
        "customers: id code",
        "orders: id customer note",
      ]);
    });
  });
}
