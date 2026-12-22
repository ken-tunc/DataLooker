import type { ForeignKey } from "../../bindings/ForeignKey";
import type { QueryColumn } from "../../bindings/QueryColumn";
import type { TableKeys } from "../../bindings/TableKeys";
import { identifier, literal } from "../query/export";
import type { GridRelations, Related } from "../query/relations";

/**
 * Where the foreign keys at either end of a table lead from its rows, each
 * opened as a table and the filter that picks the rows.
 */
export function gridRelations(
  keys: TableKeys,
  columns: readonly QueryColumn[],
  open: (schema: string, table: string, filter: string) => void,
): GridRelations {
  /** `mine` are the columns read off the row, and `theirs` the ones filtered by. */
  function lead(
    row: readonly unknown[],
    mine: string[],
    theirs: string[],
    schema: string,
    table: string,
  ): Related[] {
    const filter = matching(row, columns, mine, theirs);
    if (filter === null) return [];
    return [
      {
        label: `${schema}.${table} by ${theirs.join(", ")}`,
        open: () => open(schema, table, filter),
      },
    ];
  }

  const references = new Map<string, string>();
  for (const key of keys.foreign_keys) {
    key.from_columns.forEach((column, at) => {
      const named = `${key.to_schema}.${key.to_table}.${key.to_columns[at]}`;
      const known = references.get(column);
      references.set(column, known === undefined ? named : `${known}, ${named}`);
    });
  }

  return {
    references,
    referenced: (row, column) =>
      distinct(
        keys.foreign_keys
          .filter((key) => key.from_columns.includes(column))
          .flatMap((key) =>
            lead(row, key.from_columns, key.to_columns, key.to_schema, key.to_table),
          ),
      ),
    referencing: (row) =>
      distinct(
        keys.referenced_by.flatMap((key) =>
          lead(row, key.to_columns, key.from_columns, key.from_schema, key.from_table),
        ),
      ),
  };
}

/** One constraint can repeat another, and would lead to the same rows. */
function distinct(related: Related[]): Related[] {
  return [...new Map(related.map((one) => [one.label, one])).values()];
}

/**
 * A WHERE expression for the rows whose `theirs` hold what the row's `mine`
 * do. Null when one of them is NULL or not there: such a row names nothing,
 * and nothing can name it.
 */
function matching(
  row: readonly unknown[],
  columns: readonly QueryColumn[],
  mine: string[],
  theirs: string[],
): string | null {
  const conditions: string[] = [];
  for (const [index, name] of mine.entries()) {
    const at = columns.findIndex((column) => column.name === name);
    const value = row[at];
    const other = theirs[index];
    if (value === null || value === undefined || other === undefined) return null;
    conditions.push(`${identifier(other)} = ${comparable(value, columns[at]?.type_name ?? "")}`);
  }
  return conditions.join(" AND ");
}

/**
 * A bare `0.1` is a `numeric`, which a `real` column's 0.1 does not equal. In
 * quotes it is read as whatever type the column is.
 */
function comparable(value: unknown, typeName: string): string {
  if (typeof value === "number" && !Number.isInteger(value)) return `'${value}'`;
  return literal(value, typeName);
}

if (import.meta.vitest) {
  const { describe, expect, it, vi } = import.meta.vitest;

  const column = (name: string, type_name = "INT4"): QueryColumn => ({
    name,
    type_name,
    instant: false,
  });
  const key = (from: [string, string[]], to: [string, string[]]): ForeignKey => ({
    name: `${from[0]}_${from[1].join("_")}_fkey`,
    from_schema: "shop",
    from_table: from[0],
    from_columns: from[1],
    to_schema: "shop",
    to_table: to[0],
    to_columns: to[1],
    optional: false,
    one_to_one: false,
  });
  const columns = [column("id"), column("customer"), column("region", "TEXT")];
  const customer = key(["orders", ["customer"]], ["customers", ["id"]]);

  /** What each relation opens, as the call it makes. */
  function opened(
    keys: Partial<TableKeys>,
    pick: (relations: GridRelations) => Related[],
    types: QueryColumn[] = columns,
  ) {
    const open = vi.fn<(schema: string, table: string, filter: string) => void>();
    const relations = gridRelations({ foreign_keys: [], referenced_by: [], ...keys }, types, open);
    for (const related of pick(relations)) related.open();
    return open.mock.calls.map(([, table, filter]) => `${table} WHERE ${filter}`);
  }

  describe("gridRelations", () => {
    it("leads from a key's column to the row it names, and from no other", () => {
      const keys = { foreign_keys: [customer] };
      expect(opened(keys, (r) => r.referenced([1, 42, "eu"], "customer"))).toEqual([
        'customers WHERE "id" = 42',
      ]);
      expect(opened(keys, (r) => r.referenced([1, 42, "eu"], "region"))).toEqual([]);
    });

    it("leads from a row to the rows that name it", () => {
      const keys = {
        referenced_by: [
          key(["lines", ["order"]], ["orders", ["id"]]),
          key(["refunds", ["Order's"]], ["orders", ["id"]]),
        ],
      };
      expect(opened(keys, (r) => r.referencing([7, 42, "eu"]))).toEqual([
        'lines WHERE "order" = 7',
        'refunds WHERE "Order\'s" = 7',
      ]);
    });

    it("pairs up the columns of a key that has several, from any of them", () => {
      const place = key(["orders", ["region", "customer"]], ["places", ["area", "owner"]]);
      for (const from of ["region", "customer"]) {
        expect(
          opened({ foreign_keys: [place] }, (r) => r.referenced([1, 42, "o'x"], from)),
        ).toEqual([`places WHERE "area" = 'o''x' AND "owner" = 42`]);
      }
    });

    it("leads nowhere from a NULL, or from a cell a new row has not filled", () => {
      for (const empty of [null, undefined]) {
        expect(
          opened({ foreign_keys: [customer] }, (r) => r.referenced([1, empty, "eu"], "customer")),
        ).toEqual([]);
      }
    });

    it("offers a repeated constraint once", () => {
      expect(
        opened({ foreign_keys: [customer, { ...customer, name: "again" }] }, (r) =>
          r.referenced([1, 42, "eu"], "customer"),
        ),
      ).toHaveLength(1);
    });

    it("quotes a fraction, which bare would be another type than the column's", () => {
      const rate = key(["orders", ["rate"]], ["rates", ["rate"]]);
      expect(
        opened({ foreign_keys: [rate] }, (r) => r.referenced([0.1], "rate"), [
          column("rate", "FLOAT4"),
        ]),
      ).toEqual([`rates WHERE "rate" = '0.1'`]);
    });

    it("says what each column names", () => {
      const { references } = gridRelations(
        { foreign_keys: [customer], referenced_by: [] },
        columns,
        () => {},
      );
      expect([...references]).toEqual([["customer", "shop.customers.id"]]);
    });
  });
}
