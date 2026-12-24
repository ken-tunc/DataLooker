import type { ForeignKey } from "../../bindings/ForeignKey";
import type { KeyCondition } from "../../bindings/KeyCondition";
import type { QueryColumn } from "../../bindings/QueryColumn";
import type { TableKeys } from "../../bindings/TableKeys";
import type { GridRelations, Related } from "../query/relations";

/**
 * Where the foreign keys at either end of a table lead from its rows, each
 * opened as a table and what its rows are picked by.
 */
export function gridRelations(
  keys: TableKeys,
  columns: readonly QueryColumn[],
  open: (schema: string, table: string, conditions: KeyCondition[]) => void,
): GridRelations {
  /** `mine` are the columns read off the row, and `theirs` the ones filtered by. */
  function lead(
    row: readonly unknown[],
    mine: string[],
    theirs: string[],
    schema: string,
    table: string,
    temporal: boolean,
  ): Lead[] {
    const conditions = matching(row, columns, mine, theirs, temporal);
    if (conditions === null) return [];
    return [
      {
        label: `${schema}.${table} by ${theirs.join(", ")}`,
        from: mine.join(", "),
        conditions,
        open: () => open(schema, table, conditions),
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
            lead(row, key.from_columns, key.to_columns, key.to_schema, key.to_table, key.temporal),
          ),
      ),
    referencing: (row) =>
      distinct(
        keys.referenced_by.flatMap((key) =>
          lead(
            row,
            key.to_columns,
            key.from_columns,
            key.from_schema,
            key.from_table,
            key.temporal,
          ),
        ),
      ),
  };
}

type Lead = Related & { from: string; conditions: KeyCondition[] };

/**
 * One constraint can repeat another, and would lead to the same rows. Two that
 * lead to different rows of one table by the same columns are told apart by the
 * columns they are read from.
 */
function distinct(leads: Lead[]): Related[] {
  const kept = [
    ...new Map(leads.map((lead) => [JSON.stringify([lead.label, lead.conditions]), lead])).values(),
  ];
  return kept.map(({ label, from, open }) => ({
    label:
      kept.filter((other) => other.label === label).length > 1 ? `${label} (from ${from})` : label,
    open,
  }));
}

/**
 * What picks the rows whose `theirs` hold what the row's `mine`
 * do. Null when one of them is NULL or not there: such a row names nothing,
 * and nothing can name it. The last column of a temporal key is a range, which
 * leads to every row whose own range shares some of it.
 */
function matching(
  row: readonly unknown[],
  columns: readonly QueryColumn[],
  mine: string[],
  theirs: string[],
  temporal: boolean,
): KeyCondition[] | null {
  const conditions: KeyCondition[] = [];
  for (const [index, name] of mine.entries()) {
    const at = columns.findIndex((column) => column.name === name);
    const value = row[at];
    const other = theirs[index];
    if (value === null || value === undefined || other === undefined) return null;
    conditions.push({
      column: other,
      value,
      type_name: columns[at]?.type_name ?? "",
      overlaps: temporal && index === mine.length - 1,
    });
  }
  return conditions;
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
    temporal: false,
  });
  const columns = [column("id"), column("customer"), column("region", "TEXT")];
  const customer = key(["orders", ["customer"]], ["customers", ["id"]]);

  /** What each relation opens, its conditions in short. */
  function opened(
    keys: Partial<TableKeys>,
    pick: (relations: GridRelations) => Related[],
    types: QueryColumn[] = columns,
  ) {
    const open = vi.fn<(schema: string, table: string, conditions: KeyCondition[]) => void>();
    const relations = gridRelations(
      { primary_key: [], foreign_keys: [], referenced_by: [], ...keys },
      types,
      open,
    );
    for (const related of pick(relations)) related.open();
    return open.mock.calls.map(([, table, conditions]) => {
      const written = conditions.map(
        ({ column: name, value, type_name, overlaps }) =>
          `${name} ${overlaps ? "&&" : "="} ${type_name} ${JSON.stringify(value)}`,
      );
      return `${table}: ${written.join(", ")}`;
    });
  }

  describe("gridRelations", () => {
    it("leads from a key's column to the row it names, and from no other", () => {
      const keys = { primary_key: [], foreign_keys: [customer] };
      expect(opened(keys, (r) => r.referenced([1, 42, "eu"], "customer"))).toEqual([
        "customers: id = INT4 42",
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
        "lines: order = INT4 7",
        "refunds: Order's = INT4 7",
      ]);
    });

    it("pairs up the columns of a key that has several, from any of them", () => {
      const place = key(["orders", ["region", "customer"]], ["places", ["area", "owner"]]);
      for (const from of ["region", "customer"]) {
        expect(
          opened({ foreign_keys: [place] }, (r) => r.referenced([1, 42, "o'x"], from)),
        ).toEqual([`places: area = TEXT "o'x", owner = INT4 42`]);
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

    it("offers both of two keys that share a column and name the same table", () => {
      const address = (name: string) =>
        key(["orders", ["tenant", name]], ["addresses", ["tenant", "id"]]);
      const keys = { foreign_keys: [address("billing"), address("shipping")] };
      const types = [column("tenant"), column("billing"), column("shipping")];
      const from = (row: unknown[]) => (r: GridRelations) => r.referenced(row, "tenant");

      expect(opened(keys, from([1, 5, 6]), types)).toEqual([
        "addresses: tenant = INT4 1, id = INT4 5",
        "addresses: tenant = INT4 1, id = INT4 6",
      ]);
      const relations = gridRelations(
        { primary_key: [], ...keys, referenced_by: [] },
        types,
        () => {},
      );
      expect(from([1, 5, 6])(relations).map(({ label }) => label)).toEqual([
        "shop.addresses by tenant, id (from tenant, billing)",
        "shop.addresses by tenant, id (from tenant, shipping)",
      ]);
      expect(from([1, 5, 5])(relations).map(({ label }) => label)).toEqual([
        "shop.addresses by tenant, id",
      ]);
    });

    it("leads by a period to the rows it overlaps, in both directions", () => {
      const booked = {
        ...key(["bookings", ["room", "during"]], ["rooms", ["id", "valid"]]),
        temporal: true,
      };
      const during = "[2025-03-01,2025-03-05)";
      expect(
        opened({ foreign_keys: [booked] }, (r) => r.referenced([1, during], "room"), [
          column("room"),
          column("during", "daterange"),
        ]),
      ).toEqual([`rooms: id = INT4 1, valid && daterange "${during}"`]);
      expect(
        opened({ referenced_by: [booked] }, (r) => r.referencing([1, during]), [
          column("id"),
          column("valid", "daterange"),
        ]),
      ).toEqual([`bookings: room = INT4 1, during && daterange "${during}"`]);
    });

    it("says what each column names", () => {
      const { references } = gridRelations(
        { primary_key: [], foreign_keys: [customer], referenced_by: [] },
        columns,
        () => {},
      );
      expect([...references]).toEqual([["customer", "shop.customers.id"]]);
    });
  });
}
