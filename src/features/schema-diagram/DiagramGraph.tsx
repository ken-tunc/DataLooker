import { type KeyboardEvent, type Ref, useState } from "react";
import type { ForeignKey } from "../../bindings/ForeignKey";
import { ZoomButtons } from "../../components/ZoomButtons";
import { reveal, usePanZoom } from "../../lib/panZoom";
import { fromOf, toOf } from "./diagram";
import {
  fit,
  HEADER,
  type Layout,
  type Line,
  MARK,
  PAD,
  pathOf,
  type Placed,
  ROW,
  textOf,
  titleOf,
} from "./layout";

type Props = {
  layout: Layout;
  /** The schema the diagram is of. */
  schema: string;
  onOpenTable: (schema: string, table: string) => void;
  /** Everything drawn, for a file to be made of. */
  drawing: Ref<SVGGElement>;
};

export function DiagramGraph({ layout, schema, onOpenTable, drawing }: Props) {
  const { setViewport, measured, view, setMoved, drag, zoomBy } = usePanZoom(layout, fit);
  // The table under the pointer or holding the focus, whose lines stand out.
  const [pointed, setPointed] = useState<string | null>(null);

  /** The keyboard can reach a table that is out of view. */
  function show({ box }: Placed) {
    if (!view || !measured) return;
    setMoved(reveal(view, { ...box, height: HEADER }, measured));
  }

  const about = ({ key }: Line) => pointed !== null && [fromOf(key), toOf(key)].includes(pointed);

  return (
    <div
      ref={setViewport}
      role="group"
      aria-label={`Diagram of ${schema}`}
      className="hairline rounded-box relative min-h-0 min-w-0 flex-1 overflow-hidden border"
    >
      {view && (
        <svg className="block h-full w-full select-none">
          <rect
            width="100%"
            height="100%"
            className="cursor-grab fill-transparent active:cursor-grabbing"
            onPointerDown={drag}
          />
          <g ref={drawing} transform={`translate(${view.x} ${view.y}) scale(${view.k})`}>
            {/* Those that stand out are drawn over the rest. */}
            {[...layout.lines]
              .sort((a, b) => Number(about(a)) - Number(about(b)))
              .map((line) => (
                <KeyLine
                  key={JSON.stringify([fromOf(line.key), line.key.name])}
                  line={line}
                  pointed={about(line)}
                />
              ))}
            {layout.tables.map((placed) => (
              <TableBox
                key={placed.id}
                placed={placed}
                foreign={foreignColumns(layout.lines, placed.id)}
                schema={schema}
                onPoint={(on) => setPointed(on ? placed.id : null)}
                onFocus={() => show(placed)}
                onOpen={() => onOpenTable(placed.table.schema, placed.table.name)}
              />
            ))}
          </g>
        </svg>
      )}
      <ZoomButtons onZoom={zoomBy} onFit={() => setMoved(null)} fitLabel="Fit the diagram" />
    </div>
  );
}

function foreignColumns(lines: Line[], id: string): Set<string> {
  return new Set(lines.flatMap(({ key }) => (fromOf(key) === id ? key.from_columns : [])));
}

function describeKey(key: ForeignKey): string {
  const from = `${key.from_table} (${key.from_columns.join(", ")})`;
  const to = `${key.to_table} (${key.to_columns.join(", ")})`;
  return `${key.name}: ${from} → ${to}`;
}

function KeyLine({ line: { key, points }, pointed }: { line: Line; pointed: boolean }) {
  const [start, end] = [points[0]!, points.at(-1)!];
  const path = pathOf(points);
  return (
    <g
      role="img"
      aria-label={describeKey(key)}
      className={`fill-none ${pointed ? "stroke-primary" : "stroke-base-content/35"}`}
      strokeWidth={pointed ? 2 : 1.25}
    >
      <title>{describeKey(key)}</title>
      <path d={path} />
      {/* The end that holds the reference: none or many of its rows, or none or one. */}
      <Mark at={start} outward={points[1]!.x - start.x} many={!key.one_to_one} optional />
      <Mark at={end} outward={points.at(-2)!.x - end.x} many={false} optional={key.optional} />
      {/* A line this thin is hard to rest a pointer on. */}
      <path d={path} className="stroke-transparent" strokeWidth={10} />
    </g>
  );
}

/** Crow's foot notation, drawn as shapes: many SVG readers ignore a marker's colour. */
function Mark({
  at,
  outward,
  many,
  optional,
}: {
  at: { x: number; y: number };
  outward: number;
  many: boolean;
  optional: boolean;
}) {
  const out = Math.sign(outward);
  const bar = (by: number) => `M ${at.x + by * out} ${at.y - 5} v 10`;
  const foot = `M ${at.x} ${at.y - 5} L ${at.x + 10 * out} ${at.y} L ${at.x} ${at.y + 5}`;
  return (
    <>
      <path d={many ? foot : bar(7)} />
      {optional ? (
        <circle cx={at.x + (many ? 14 : 12) * out} cy={at.y} r={4} className="fill-base-100" />
      ) : (
        <path d={bar(11)} />
      )}
    </>
  );
}

function TableBox({
  placed: { table, box },
  foreign,
  schema,
  onPoint,
  onFocus,
  onOpen,
}: {
  placed: Placed;
  foreign: Set<string>;
  schema: string;
  onPoint: (on: boolean) => void;
  onFocus: () => void;
  onOpen: () => void;
}) {
  const text = textOf(table, schema, box.width);

  function onKeyDown(event: KeyboardEvent<SVGGElement>) {
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    onOpen();
  }

  return (
    <g
      role="group"
      aria-label={titleOf(table, schema)}
      transform={`translate(${box.x} ${box.y})`}
      onPointerEnter={() => onPoint(true)}
      onPointerLeave={() => onPoint(false)}
    >
      <rect
        width={box.width}
        height={box.height}
        rx={8}
        className={`stroke-base-content/25 ${table.schema === schema ? "fill-base-200" : "fill-base-100"}`}
      />
      <g
        role="button"
        tabIndex={0}
        aria-label={`Open ${table.schema}.${table.name}`}
        className="group cursor-pointer outline-none"
        onClick={onOpen}
        onKeyDown={onKeyDown}
        onFocus={(event) => {
          onPoint(true);
          // A press focuses too, and moving the table then would take it from
          // under the pointer before the click.
          if (event.currentTarget.matches(":focus-visible")) onFocus();
        }}
        onBlur={() => onPoint(false)}
      >
        <title>{`Open ${table.schema}.${table.name}`}</title>
        <rect
          width={box.width}
          height={HEADER}
          rx={8}
          className="group-hover:fill-base-300 group-focus-visible:stroke-primary fill-transparent"
          strokeWidth={2}
        />
        <text x={PAD} y={20} className="fill-base-content text-[13px] font-medium">
          {text.title}
        </text>
      </g>
      {table.columns.length > 0 && (
        <path d={`M 0 ${HEADER} H ${box.width}`} className="stroke-base-content/25 fill-none" />
      )}
      {table.columns.map((column, index) => {
        const y = HEADER + index * ROW + 14;
        const drawn = text.columns[index]!;
        const mark = [column.primary_key && "PK", foreign.has(column.name) && "FK"]
          .filter(Boolean)
          .join(" ");
        const whole = `${column.name} ${column.data_type}${column.nullable ? "" : " not null"}`;
        return (
          <g key={column.name}>
            <title>{whole}</title>
            <text
              x={PAD}
              y={y}
              className={`text-[9px] font-semibold ${column.primary_key ? "fill-warning" : "fill-info"}`}
            >
              {mark}
            </text>
            <text
              x={PAD + MARK}
              y={y}
              className={`font-mono text-[11px] ${column.nullable ? "fill-muted" : "fill-base-content"}`}
            >
              {drawn.name}
            </text>
            <text
              x={box.width - PAD}
              y={y}
              textAnchor="end"
              className="fill-faint font-mono text-[11px]"
            >
              {drawn.type}
            </text>
          </g>
        );
      })}
    </g>
  );
}
