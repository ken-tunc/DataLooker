import { Graph, layout as arrange } from "@dagrejs/dagre";
import type { DiagramTable } from "../../bindings/DiagramTable";
import type { ForeignKey } from "../../bindings/ForeignKey";
import type { SchemaDiagram } from "../../bindings/SchemaDiagram";
import type { Box, Size, View } from "../../lib/panZoom";
import { fromOf, idOf, toOf } from "./diagram";

export const HEADER = 30;
export const ROW = 20;
export const PAD = 10;
/** Left of a column's name, where the keys it is part of are marked. */
export const MARK = 36;
/** Between a column's name and its type. */
const BETWEEN = 16;
/** Under the last row, so that it does not sit on the box's rounded corner. */
const FOOT = 6;

const WIDTH = { min: 140, max: 360 };
/** Of one character at the size a table's name and a column are drawn at. */
const TITLE_CHARACTER = 7.9;
const CHARACTER = 6.7;

const GAP = { x: 110, y: 36 };
/** How far a line runs straight out of a table: past the mark at its end. */
const STUB = 24;

type Point = { x: number; y: number };

/** `points` run from the table that holds the reference to the one it names. */
export type Line = { key: ForeignKey; points: Point[] };

export type Placed = { table: DiagramTable; id: string; box: Box };

export type Layout = Size & { tables: Placed[]; lines: Line[] };

/**
 * A table to the right of those it references, so that the diagram reads from
 * what stands alone to what is made of it. Tables nothing joins are put in
 * rows underneath: the arrangement would stack them in one endless column.
 */
export function layout(diagram: SchemaDiagram, schema: string): Layout {
  const joined = new Set(diagram.foreign_keys.flatMap((key) => [fromOf(key), toOf(key)]));
  const graph = new Graph({ multigraph: true });
  graph.setGraph({ rankdir: "LR", ranksep: GAP.x, nodesep: GAP.y, edgesep: 16 });
  for (const table of diagram.tables) {
    if (joined.has(idOf(table))) graph.setNode(idOf(table), sizeOf(table, schema));
  }
  diagram.foreign_keys.forEach((key, index) => {
    if (fromOf(key) !== toOf(key)) graph.setEdge(toOf(key), fromOf(key), {}, String(index));
  });
  if (graph.nodeCount() > 0) arrange(graph);

  const boxes = new Map<string, Box>();
  for (const id of graph.nodes()) {
    // Placed by its centre.
    const { x, y, width, height } = graph.node(id) as Box;
    boxes.set(id, { x: x - width / 2, y: y - height / 2, width, height });
  }
  const columns = columnsOf([...boxes.values()]);
  const tables = new Map(diagram.tables.map((table) => [idOf(table), table]));
  const routed = diagram.foreign_keys.map((key, index): Line => {
    const [from, to] = [fromOf(key), toOf(key)];
    const start = { box: boxes.get(from)!, y: rowOf(tables.get(from)!, key.from_columns) };
    const end = { box: boxes.get(to)!, y: rowOf(tables.get(to)!, key.to_columns) };
    if (from === to) return { key, points: loop(start, end) };
    const { points } = graph.edge(to, from, String(index)) as { points: Point[] };
    return { key, points: route(start, end, [...points].reverse(), columns) };
  });

  // The arrangement measures only the tables, and a line can pass above or
  // below them all.
  const levels = routed.flatMap(({ points }) => points.map(({ y }) => y));
  const above = Math.min(0, ...levels);
  for (const [id, box] of boxes) boxes.set(id, { ...box, y: box.y - above });
  const lines = routed.map(({ key, points }) => ({
    key,
    points: points.map(({ x, y }) => ({ x, y: y - above })),
  }));

  let bottom = Math.max(
    0,
    ...[...boxes.values()].map((box) => box.y + box.height),
    ...levels.map((y) => y - above),
  );
  // A loop runs outside its table's right side.
  let right = Math.max(
    0,
    ...[...boxes.values()].map((box) => box.x + box.width),
    ...lines.flatMap(({ points }) => points.map(({ x }) => x)),
  );
  const alone = diagram.tables.filter((table) => !joined.has(idOf(table)));
  const sizes = alone.map((table) => sizeOf(table, schema));
  const rows = inRows(sizes, Math.max(right, squareWidth(sizes)));
  const top = bottom === 0 ? 0 : bottom + GAP.y * 2;
  alone.forEach((table, index) => {
    const box = rows[index]!;
    boxes.set(idOf(table), { ...box, y: box.y + top });
    bottom = Math.max(bottom, top + box.y + box.height);
    right = Math.max(right, box.x + box.width);
  });

  return {
    tables: diagram.tables.map((table) => ({
      table,
      id: idOf(table),
      box: boxes.get(idOf(table))!,
    })),
    lines,
    width: right,
    height: bottom,
  };
}

/** The whole diagram in view and no larger than life, in the middle. */
export function fit(drawing: Size, viewport: Size): View {
  const margin = 24;
  const k = Math.min(
    1,
    Math.max(
      0.05,
      Math.min(
        (viewport.width - margin * 2) / drawing.width,
        (viewport.height - margin * 2) / drawing.height,
      ),
    ),
  );
  return {
    k,
    x: (viewport.width - drawing.width * k) / 2,
    y: (viewport.height - drawing.height * k) / 2,
  };
}

/** Characters drawn at twice the width of a Latin one: Chinese, Japanese, Korean and emoji. */
const WIDE =
  /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\ufe30-\ufe6f\uff00-\uff60\uffe0-\uffe6\u{1f300}-\u{1faff}\u{20000}-\u{3fffd}]/u;

function lengthOf(text: string): number {
  let length = 0;
  for (const character of text) length += WIDE.test(character) ? 2 : 1;
  return length;
}

/** Cut to the width it has, since SVG text neither wraps nor clips itself. */
function clip(text: string, width: number, character = CHARACTER): string {
  // A width made of whole characters can come out a hair under them.
  const fits = Math.floor(width / character + 1e-6);
  if (lengthOf(text) <= fits) return text;
  let kept = "";
  let length = 0;
  for (const next of text) {
    length += lengthOf(next);
    if (length > fits - 1) break;
    kept += next;
  }
  return `${kept}…`;
}

/** A table of another schema than the diagram's is named with its own. */
export const titleOf = (table: DiagramTable, schema: string) =>
  table.schema === schema ? table.name : `${table.schema}.${table.name}`;

/** What a table's name and each column's name and type are cut to. */
export function textOf(table: DiagramTable, schema: string, width: number) {
  const inner = width - PAD * 2;
  return {
    title: clip(titleOf(table, schema), inner, TITLE_CHARACTER),
    columns: table.columns.map((column) => {
      const row = inner - MARK - BETWEEN;
      // The name gives way last: a type is cut to what it leaves, but to no
      // less than a third of the row.
      const type = clip(
        column.data_type,
        Math.max(row / 3, row - lengthOf(column.name) * CHARACTER),
      );
      return { name: clip(column.name, row - lengthOf(type) * CHARACTER), type };
    }),
  };
}

function sizeOf(table: DiagramTable, schema: string): Size {
  const widest = Math.max(
    lengthOf(titleOf(table, schema)) * TITLE_CHARACTER,
    ...table.columns.map(
      ({ name, data_type }) => MARK + BETWEEN + (lengthOf(name) + lengthOf(data_type)) * CHARACTER,
    ),
  );
  return {
    width: Math.min(WIDTH.max, Math.max(WIDTH.min, Math.ceil(widest) + PAD * 2)),
    height: HEADER + (table.columns.length === 0 ? 0 : table.columns.length * ROW + FOOT),
  };
}

/** The middle of the row a key is drawn from: its first column's. */
function rowOf(table: DiagramTable, columns: string[]): number {
  const at = table.columns.findIndex(({ name }) => name === columns[0]);
  return at === -1 ? HEADER / 2 : HEADER + at * ROW + ROW / 2;
}

/** Left and right of each column of tables: a line turns only between them. */
type Extent = { centre: number; left: number; right: number };

function columnsOf(boxes: Box[]): Extent[] {
  const extents: Extent[] = [];
  for (const box of boxes) {
    const centre = box.x + box.width / 2;
    const column = extents.find((extent) => Math.abs(extent.centre - centre) < 1);
    if (column) {
      column.left = Math.min(column.left, box.x);
      column.right = Math.max(column.right, box.x + box.width);
    } else {
      extents.push({ centre, left: box.x, right: box.x + box.width });
    }
  }
  return extents;
}

type End = { box: Box; y: number };

function loop(start: End, end: End): Point[] {
  const x = start.box.x + start.box.width;
  const from = start.box.y + start.y;
  const to = end.box.y + end.y;
  return [
    { x, y: from },
    { x: x + STUB * 1.5, y: from },
    { x: x + STUB * 1.5, y: to },
    { x, y: to },
  ];
}

/**
 * From row to row, crossing each column of tables on the level the
 * arrangement kept clear for it. `points` are the arrangement's, from `start`
 * to `end`; those between two columns say nothing more.
 */
function route(start: End, end: End, points: Point[], columns: Extent[]): Point[] {
  const columnAt = (x: number) => columns.find(({ centre }) => Math.abs(centre - x) < 1);
  // Two tables that reference each other are drawn with one of the lines
  // running backwards.
  const rightward = start.box.x < end.box.x;
  const own = [start, end].map(({ box }) => columnAt(box.x + box.width / 2)!);
  const across = ({ left, right }: Extent, y: number): Point[] =>
    rightward
      ? [
          { x: left, y },
          { x: right, y },
        ]
      : [
          { x: right, y },
          { x: left, y },
        ];

  const between = points.flatMap((point) => {
    const column = columnAt(point.x);
    return column && !own.includes(column) ? across(column, point.y) : [];
  });
  const out = rightward ? 1 : -1;
  const [first, last] = [start.box.y + start.y, end.box.y + end.y];
  return [
    { x: rightward ? start.box.x + start.box.width : start.box.x, y: first },
    { x: (rightward ? own[0]!.right : own[0]!.left) + STUB * out, y: first },
    ...between,
    { x: (rightward ? own[1]!.left : own[1]!.right) - STUB * out, y: last },
    { x: rightward ? end.box.x : end.box.x + end.box.width, y: last },
  ];
}

/** About as wide as it is tall, for tables with nothing above to line up with. */
function squareWidth(sizes: Size[]): number {
  const area = sizes.reduce(
    (sum, { width, height }) => sum + (width + GAP.y) * (height + GAP.y),
    0,
  );
  return Math.sqrt(area) * 1.3;
}

function inRows(sizes: Size[], width: number): Box[] {
  let x = 0;
  let y = 0;
  let tallest = 0;
  return sizes.map((size) => {
    if (x > 0 && x + size.width > width) {
      x = 0;
      y += tallest + GAP.y;
      tallest = 0;
    }
    const box = { x, y, ...size };
    x += size.width + GAP.y;
    tallest = Math.max(tallest, size.height);
    return box;
  });
}

/** Straight along a level and in one curve from a level to the next. */
export function pathOf(points: Point[]): string {
  return points
    .map(({ x, y }, index) => {
      const before = points[index - 1];
      if (!before) return `M ${x} ${y}`;
      if (before.y === y || before.x === x) return `L ${x} ${y}`;
      const middle = (before.x + x) / 2;
      return `C ${middle} ${before.y}, ${middle} ${y}, ${x} ${y}`;
    })
    .join(" ");
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;

  const table = (name: string, columns: string[] = ["id"]): DiagramTable => ({
    schema: "shop",
    name,
    columns: columns.map((column) => ({
      name: column,
      data_type: "integer",
      nullable: false,
      primary_key: column === "id",
    })),
  });
  const key = (from: string, column: string, to: string): ForeignKey => ({
    name: `${from}_${column}`,
    from_schema: "shop",
    from_table: from,
    from_columns: [column],
    to_schema: "shop",
    to_table: to,
    to_columns: ["id"],
    optional: false,
    one_to_one: false,
    temporal: false,
  });
  const boxOf = (placed: Layout, name: string) =>
    placed.tables.find((each) => each.table.name === name)!.box;
  const overlap = (a: Box, b: Box) =>
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

  describe("layout", () => {
    it("puts a table to the right of what it references, joined row to row", () => {
      const placed = layout(
        {
          tables: [table("customers"), table("orders", ["id", "customer"])],
          foreign_keys: [key("orders", "customer", "customers")],
        },
        "shop",
      );
      const [customers, orders] = [boxOf(placed, "customers"), boxOf(placed, "orders")];

      expect(orders.x).toBeGreaterThan(customers.x + customers.width);
      const { points } = placed.lines[0]!;
      expect(points[0]).toEqual({ x: orders.x, y: orders.y + HEADER + ROW * 1.5 });
      expect(points.at(-1)).toEqual({
        x: customers.x + customers.width,
        y: customers.y + HEADER + ROW / 2,
      });
    });

    it("keeps every table clear of the others, joined or not, and inside the drawing", () => {
      const names = Array.from({ length: 30 }, (_, i) => `t${i}`);
      const placed = layout(
        {
          tables: names.map((name, i) => table(name, ["id", "a", "b", "c"].slice(0, 1 + (i % 4)))),
          // The last ten are joined to nothing.
          foreign_keys: names
            .slice(1, 20)
            .map((name, i) => key(name, "a", `t${Math.floor(i / 3)}`)),
        },
        "shop",
      );

      placed.tables.forEach(({ box }, i) => {
        expect(box.x).toBeGreaterThanOrEqual(0);
        expect(box.x + box.width).toBeLessThanOrEqual(placed.width);
        expect(box.y + box.height).toBeLessThanOrEqual(placed.height);
        for (const other of placed.tables.slice(i + 1)) expect(overlap(box, other.box)).toBe(false);
      });
    });

    it("takes a line past the tables between its ends, not through them", () => {
      const placed = layout(
        {
          tables: [
            table("a"),
            table("b", ["id", "a"]),
            table("c", ["id", "b"]),
            table("d", ["id", "c", "a"]),
          ],
          foreign_keys: [
            key("b", "a", "a"),
            key("c", "b", "b"),
            key("d", "c", "c"),
            key("d", "a", "a"),
          ],
        },
        "shop",
      );
      const line = placed.lines.find((each) => each.key.name === "d_a")!;

      for (const name of ["b", "c"]) {
        const box = boxOf(placed, name);
        const levels = line.points.filter(({ x }) => x >= box.x && x <= box.x + box.width);
        expect(levels.length).toBeGreaterThan(0);
        for (const { y } of levels) expect(y < box.y || y > box.y + box.height).toBe(true);
      }
    });

    it("keeps the lines that run past a table inside the drawing and off the tables beneath", () => {
      const references = "t1 t0,t1 t0,t1 t0,t1 t0,t2 t1,t2 t1,t2 t0,t3 t0,t3 t1,t3 t2,t3 t1".split(
        ",",
      );
      const placed = layout(
        {
          tables: [
            table("alone"),
            table("t0"),
            table("t1", ["id", "a"]),
            table("t2"),
            table("t3", ["id", "a"]),
          ],
          foreign_keys: references.map((reference, index) => {
            const [from, to] = reference.split(" ");
            return { ...key(from!, "id", to!), name: String(index) };
          }),
        },
        "shop",
      );
      const levels = placed.lines.flatMap(({ points }) => points.map(({ y }) => y));

      expect(Math.min(...levels)).toBeGreaterThanOrEqual(0);
      expect(Math.max(...levels)).toBeLessThan(boxOf(placed, "alone").y);
    });

    it("draws tables that reference each other, and one that references itself", () => {
      const placed = layout(
        {
          tables: [table("a", ["id", "b"]), table("b", ["id", "a", "parent"])],
          foreign_keys: [key("a", "b", "b"), key("b", "a", "a"), key("b", "parent", "b")],
        },
        "shop",
      );
      const b = boxOf(placed, "b");

      const loops = placed.lines[2]!.points;
      expect(loops[0]).toEqual({ x: b.x + b.width, y: b.y + HEADER + ROW * 2.5 });
      expect(loops.at(-1)).toEqual({ x: b.x + b.width, y: b.y + HEADER + ROW * 0.5 });
      for (const { points } of placed.lines) {
        for (const { x } of points) expect(x).toBeLessThanOrEqual(placed.width);
      }
      // Each leaves and arrives at the sides that face each other.
      const [ab, ba] = placed.lines.map(({ points }) => [points[0]!.x, points.at(-1)!.x]);
      expect(ab).toEqual([...ba!].reverse());
    });

    it("draws a schema with nothing in it", () => {
      expect(layout({ tables: [], foreign_keys: [] }, "shop")).toMatchObject({
        width: 0,
        height: 0,
      });
    });
  });

  describe("textOf", () => {
    it("cuts a type before the name beside it", () => {
      const wide = table("t");
      wide.columns = [
        {
          name: "a_name_of_some_length",
          data_type: "timestamp(3) without time zone",
          nullable: true,
          primary_key: false,
        },
      ];
      const [column] = textOf(wide, "shop", 300).columns;
      expect(column!.name).toBe("a_name_of_some_length");
      expect(column!.type).toMatch(/^timestamp.*…$/);
    });

    it("cuts nothing in a table as wide as its longest row", () => {
      for (let length = 1; length < 30; length++) {
        const exact = table("t", ["n".repeat(length)]);
        exact.columns[0]!.data_type = "timestamp without time zone".slice(0, 18);
        const { width } = sizeOf(exact, "shop");
        if (width === WIDTH.max) continue;
        const [column] = textOf(exact, "shop", width).columns;
        expect(column).toEqual({ name: "n".repeat(length), type: "timestamp without " });
      }
    });

    it("counts a full-width character as two", () => {
      expect(clip("注文明細", 5 * CHARACTER)).toBe("注文…");
      expect(clip("注文明細", 8 * CHARACTER)).toBe("注文明細");
    });
  });
}
