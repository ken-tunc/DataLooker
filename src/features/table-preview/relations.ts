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
    temporal: boolean,
  ): Lead[] {
    const filter = matching(row, columns, mine, theirs, temporal);
    if (filter === null) return [];
    return [
      {
        label: `${schema}.${table} by ${theirs.join(", ")}`,
        from: mine.join(", "),
        filter,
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

type Lead = Related & { from: string; filter: string };

/**
 * One constraint can repeat another, and would lead to the same rows. Two that
 * lead to different rows of one table by the same columns are told apart by the
 * columns they are read from.
 */
function distinct(leads: Lead[]): Related[] {
  const kept = [
    ...new Map(leads.map((lead) => [JSON.stringify([lead.label, lead.filter]), lead])).values(),
  ];
  return kept.map(({ label, from, open }) => ({
    label:
      kept.filter((other) => other.label === label).length > 1 ? `${label} (from ${from})` : label,
    open,
  }));
}

/**
 * A WHERE expression for the rows whose `theirs` hold what the row's `mine`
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
): string | null {
  const conditions: string[] = [];
  for (const [index, name] of mine.entries()) {
    const at = columns.findIndex((column) => column.name === name);
    const value = row[at];
    const other = theirs[index];
    if (value === null || value === undefined || other === undefined) return null;
    const operator = temporal && index === mine.length - 1 ? "&&" : "=";
    conditions.push(
      `${identifier(other)} ${operator} ${comparable(value, columns[at]?.type_name ?? "")}`,
    );
  }
  return conditions.join(" AND ");
}

/**
 * The types whose values another type at the other end may misread or refuse,
 * by the names sqlx and `format_type` give them, which PostgreSQL reads as well.
 */
const PAIRED = /^(float4|float8|numeric|date|time|timestamp|timestamptz|inet|cidr)$/i;

/**
 * A quoted value is read as whatever type the column it is compared with is,
 * and the two ends of a key may differ: a `date` would drop the time of the
 * `timestamp` it references, and an `integer` fail on a fraction. So it is cast
 * to the type it came from. A whole number needs neither, and is written bare
 * so that an index on the column still serves. The padding of a `char(n)` means
 * nothing to another, but a `varchar` at the other end would be compared with it.
 */
function comparable(value: unknown, typeName: string): string {
  const exact = /^(int8|numeric)$/i.test(typeName);
  if (exact && typeof value === "string" && /^-?\d+(\.\d+)?$/.test(value)) return value;
  // sqlx's name for it; the one-byte `"char"` keeps its quotes.
  if (typeName === "CHAR" && typeof value === "string") {
    return literal(value.replace(/ +$/, ""), typeName);
  }
  if (PAIRED.test(typeName) && !Number.isInteger(value)) {
    return `${literal(String(value), typeName)}::${typeName.toLowerCase()}`;
  }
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
    temporal: false,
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
    const relations = gridRelations(
      { primary_key: [], foreign_keys: [], referenced_by: [], ...keys },
      types,
      open,
    );
    for (const related of pick(relations)) related.open();
    return open.mock.calls.map(([, table, filter]) => `${table} WHERE ${filter}`);
  }

  describe("gridRelations", () => {
    it("leads from a key's column to the row it names, and from no other", () => {
      const keys = { primary_key: [], foreign_keys: [customer] };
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

    it("offers both of two keys that share a column and name the same table", () => {
      const address = (name: string) =>
        key(["orders", ["tenant", name]], ["addresses", ["tenant", "id"]]);
      const keys = { foreign_keys: [address("billing"), address("shipping")] };
      const types = [column("tenant"), column("billing"), column("shipping")];
      const from = (row: unknown[]) => (r: GridRelations) => r.referenced(row, "tenant");

      expect(opened(keys, from([1, 5, 6]), types)).toEqual([
        'addresses WHERE "tenant" = 1 AND "id" = 5',
        'addresses WHERE "tenant" = 1 AND "id" = 6',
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

    it("leaves a numeric bare, which an integer column may be too narrow to read", () => {
      const line = key(["lines", ["order"]], ["orders", ["id"]]);
      for (const id of ["3000000000", "1.5"]) {
        expect(
          opened({ referenced_by: [line] }, (r) => r.referencing([id]), [column("id", "NUMERIC")]),
        ).toEqual([`lines WHERE "order" = ${id}`]);
      }
      expect(
        opened({ referenced_by: [line] }, (r) => r.referencing(["NaN"]), [column("id", "NUMERIC")]),
      ).toEqual([`lines WHERE "order" = 'NaN'::numeric`]);
    });

    it("drops the padding of a char(n), which a varchar at the other end does not have", () => {
      const country = key(["cities", ["country"]], ["countries", ["code"]]);
      expect(
        opened({ foreign_keys: [country] }, (r) => r.referenced([" ab  "], "country"), [
          column("country", "CHAR"),
        ]),
      ).toEqual([`countries WHERE "code" = ' ab'`]);
    });

    it("reads a value as the type it came from, which the other end's may not be", () => {
      const end = key(["lines", ["ref"]], ["orders", ["id"]]);
      for (const [type, value, written] of [
        ["FLOAT8", 1.5, "'1.5'::float8"],
        ["FLOAT8", 2, "2"],
        ["TIMESTAMP", "2025-01-01 10:00:00.0", "'2025-01-01 10:00:00.0'::timestamp"],
        ["inet", "10.0.0.1/8", "'10.0.0.1/8'::inet"],
        ["UUID", "a0", "'a0'"],
      ] as const) {
        expect(
          opened({ referenced_by: [end] }, (r) => r.referencing([value]), [column("id", type)]),
        ).toEqual([`lines WHERE "ref" = ${written}`]);
      }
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
      ).toEqual([`rooms WHERE "id" = 1 AND "valid" && '${during}'`]);
      expect(
        opened({ referenced_by: [booked] }, (r) => r.referencing([1, during]), [
          column("id"),
          column("valid", "daterange"),
        ]),
      ).toEqual([`bookings WHERE "room" = 1 AND "during" && '${during}'`]);
    });

    it("quotes a fraction, which bare would be another type than the column's", () => {
      const rate = key(["orders", ["rate"]], ["rates", ["rate"]]);
      expect(
        opened({ foreign_keys: [rate] }, (r) => r.referenced([0.1], "rate"), [
          column("rate", "FLOAT4"),
        ]),
      ).toEqual([`rates WHERE "rate" = '0.1'::float4`]);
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
