import { ChevronRight, Eye, EyeOff, RotateCw, Workflow } from "lucide-react";
import { useState } from "react";
import type { HiddenColumn } from "../../bindings/HiddenColumn";
import type { UserTypeKind } from "../../bindings/UserTypeKind";
import { useFixedRows } from "../../lib/fixedRows";
import { describeError } from "../../lib/invoke";
import { useToast } from "../../components/useToast";
import { useHiddenColumns, useSetHidden } from "../agents/hooks";
import { useDriver } from "../connections/hooks";
import { formatBytes } from "../query-estimate/format";
import { HiddenTablesDialog } from "./HiddenTablesDialog";
import { hideTables } from "./hiddenTables";
import {
  useColumnsOf,
  useHiddenTables,
  useIndexesOf,
  useRefreshSchemaTree,
  useSchemaTree,
} from "./hooks";
import {
  type ColumnsState,
  type IndexesState,
  KIND_LABELS,
  openTables,
  ROUTINE_LABELS,
  tableRowId,
  type TreeRow,
  treeRows,
} from "./rows";

const ROW_HEIGHT = 26;

/**
 * A name gives way last: what is beside it — a type, a comment, a size — is
 * cut first, and the name only once it alone is too wide.
 */
const NAME = "max-w-full shrink-0 truncate";

/** Indent per depth: a flat list has no nesting of its own. */
const INDENTS = ["pl-2", "pl-6", "pl-10", "pl-14", "pl-18"];

/** What a row can open: a table, a routine's definition, or a schema's diagram. */
export type Openers = {
  onOpenTable: (schema: string, table: string) => void;
  onOpenRoutine: (schema: string, name: string, args: string) => void;
  /** Null where the driver has no foreign keys to draw. */
  onOpenDiagram: ((schema: string) => void) | null;
};

type Props = { connectionId: string } & Openers;

export function SchemaTree({ connectionId, onOpenDiagram, ...openers }: Props) {
  const driver = useDriver(connectionId);
  const tree = useSchemaTree(connectionId);
  // Taken apart: the query object is new on every render, and the layout below
  // would be done again with it.
  const { data: patterns, isPending: patternsPending } = useHiddenTables(connectionId);
  const refresh = useRefreshSchemaTree(connectionId);
  // State, not a ref: see ResultGrid.
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const [filter, setFilter] = useState("");
  const [choosing, setChoosing] = useState(false);
  // Not kept: a look at what is hidden, not a change to it.
  const [revealed, setRevealed] = useState(false);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());

  function toggle(id: string) {
    setExpanded((current) => {
      const next = new Set(current);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }

  // Only open tables are read, and the cache answers a second opening.
  const columns = useColumnsOf(connectionId, openTables(expanded));
  const columnsOf = (schema: string, table: string): ColumnsState =>
    columns.get(tableRowId(schema, table)) ?? { status: "reading" };
  const indexes = useIndexesOf(connectionId, openTables(expanded));
  const indexesOf = (schema: string, table: string): IndexesState =>
    indexes.get(tableRowId(schema, table)) ?? { status: "reading" };
  // Waited for, so that what is hidden does not flash by first. Patterns that
  // could not be read hide nothing.
  const waiting = tree.isPending || patternsPending;
  const kept = tree.data && !waiting ? hideTables(tree.data, patterns ?? "") : null;
  const shown = revealed ? tree.data : kept?.tree;
  const rows = kept && shown ? treeRows(shown, expanded, filter, columnsOf, indexesOf) : [];

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-1 p-2">
        <input
          className="input input-sm grow"
          placeholder="Filter by name"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
        />
        <button
          type="button"
          className="btn btn-ghost btn-sm btn-square"
          aria-label="Hide tables by name"
          title="Hide tables by name"
          // Without what is stored, a save would replace it unseen.
          disabled={!tree.data || patterns === undefined}
          onClick={() => setChoosing(true)}
        >
          <EyeOff className="size-4" />
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm btn-square"
          aria-label="Reload the schema"
          disabled={tree.isFetching}
          onClick={() => void refresh()}
        >
          {tree.isFetching ? (
            <span className="loading loading-spinner loading-xs" />
          ) : (
            <RotateCw className="size-4" />
          )}
        </button>
      </div>

      {waiting && !tree.isError && <Skeleton />}

      {tree.isError && (
        <div
          role="alert"
          className="alert alert-soft alert-error alert-vertical m-2 justify-items-start text-start text-sm"
        >
          <span className="wrap-anywhere">{describeError(tree.error)}</span>
          <button type="button" className="btn btn-xs" onClick={() => tree.refetch()}>
            Retry
          </button>
        </div>
      )}

      {kept && rows.length === 0 && (
        <p className="text-faint p-3 text-sm">
          {filter.trim() !== ""
            ? "Nothing matches the filter."
            : kept.hidden > 0
              ? "Every table is hidden."
              : "This database has no schemas."}
        </p>
      )}

      <div ref={setScroller} className="min-h-0 flex-1 overflow-auto">
        <Rows
          connectionId={connectionId}
          rows={rows}
          scroller={scroller}
          onToggle={toggle}
          onOpenDiagram={driver === "postgres" ? onOpenDiagram : null}
          {...openers}
        />
      </div>

      {kept && kept.hidden > 0 && (
        <div className="text-faint border-base-300 flex shrink-0 items-center justify-between border-t px-2 py-1 text-xs">
          <span>
            {kept.hidden} hidden table{kept.hidden === 1 ? "" : "s"}
          </span>
          <button
            type="button"
            className="btn btn-ghost btn-xs"
            onClick={() => setRevealed(!revealed)}
          >
            {revealed ? "Hide" : "Show"}
          </button>
        </div>
      )}

      {choosing && tree.data && patterns !== undefined && (
        <HiddenTablesDialog
          connectionId={connectionId}
          tree={tree.data}
          stored={patterns}
          // Still revealed, the tables just named would stay in sight.
          onSaved={() => setRevealed(false)}
          onClose={() => setChoosing(false)}
        />
      )}
    </div>
  );
}

function Rows({
  connectionId,
  rows,
  scroller,
  onToggle,
  ...openers
}: {
  connectionId: string;
  rows: TreeRow[];
  scroller: HTMLDivElement | null;
  onToggle: (id: string) => void;
} & Openers) {
  // State, not a ref: React attaches a parent's ref after its children's
  // effects have run.
  const [list, setList] = useState<HTMLUListElement | null>(null);
  const shown = useFixedRows({
    scroller,
    list,
    count: rows.length,
    rowHeight: ROW_HEIGHT,
    overscan: 16,
  });

  return (
    <ul ref={setList} className="relative m-0 list-none p-0" style={{ height: shown.totalHeight }}>
      {shown.rows.map((item) => {
        const row = rows[item.index];
        if (!row) return null;
        return (
          <li
            key={row.id}
            className="absolute flex w-full items-center"
            style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}
          >
            <Row connectionId={connectionId} row={row} onToggle={onToggle} {...openers} />
          </li>
        );
      })}
    </ul>
  );
}

function Row({
  connectionId,
  row,
  onToggle,
  onOpenTable,
  onOpenRoutine,
  onOpenDiagram,
}: {
  connectionId: string;
  row: TreeRow;
  onToggle: (id: string) => void;
} & Openers) {
  const indent = INDENTS[row.indent] ?? "pl-18";

  if (row.kind === "note") {
    return <span className={`text-faint truncate py-0.5 pr-2 text-xs ${indent}`}>{row.text}</span>;
  }

  if (row.kind === "column") {
    return (
      <span className="hover:bg-base-200 group flex w-full min-w-0 items-center">
        <span
          className={`flex min-w-0 grow items-baseline gap-2 truncate py-0.5 pr-2 text-sm ${indent}`}
          title={row.comment ?? undefined}
        >
          <span className={NAME}>{row.name}</span>
          <span className="text-faint truncate text-xs">
            {row.dataType}
            {row.nullable ? "" : " not null"}
          </span>
          {row.comment && (
            <span className="text-faint min-w-8 shrink-[2] truncate text-xs italic">
              {row.comment}
            </span>
          )}
        </span>
        <HideFromAgents
          connectionId={connectionId}
          schema={row.schema}
          table={row.table}
          column={row.name}
        />
      </span>
    );
  }

  if (row.kind === "sequence") {
    // No value is either a sequence never drawn on or one the role may not
    // read, which cannot be told apart, so neither is claimed.
    const beside = [row.lastValue, row.ownedBy && `owned by ${row.ownedBy}`]
      .filter(Boolean)
      .join(" · ");
    return (
      <span
        className={`flex w-full items-baseline gap-2 py-0.5 pr-2 text-sm ${indent}`}
        title={row.comment ?? undefined}
      >
        <span className={NAME}>{row.name}</span>
        <span className="text-faint truncate text-xs">{beside}</span>
      </span>
    );
  }

  if (row.kind === "index") {
    const traits = [
      `${row.method} (${row.keys})`,
      row.primary ? "primary key" : row.unique ? "unique" : null,
      formatBytes(row.bytes),
    ];
    return (
      <span className={`flex w-full items-baseline gap-2 py-0.5 pr-2 text-sm ${indent}`}>
        <span className={NAME}>{row.name}</span>
        <span className="text-faint truncate text-xs">{traits.filter(Boolean).join(" · ")}</span>
      </span>
    );
  }

  if (row.kind === "member") {
    return (
      <span className={`flex w-full items-baseline gap-2 py-0.5 pr-2 text-sm ${indent}`}>
        <span className={NAME}>{row.name}</span>
        {row.dataType && <span className="text-faint truncate text-xs">{row.dataType}</span>}
      </span>
    );
  }

  if (row.kind === "type") {
    const label = (
      <>
        <span className={NAME}>{row.name}</span>
        <span className="text-faint truncate text-xs">{describeType(row.typeKind, row.base)}</span>
      </>
    );
    // An enum's labels and a composite's attributes are under a chevron;
    // a domain or a range has nothing under it.
    return row.expanded === null ? (
      <span
        className={`flex w-full items-baseline gap-2 py-0.5 pr-2 text-sm ${indent}`}
        title={row.comment ?? undefined}
      >
        {label}
      </span>
    ) : (
      <button
        type="button"
        aria-expanded={row.expanded}
        className={`hover:bg-base-200 flex w-full cursor-pointer items-baseline gap-1 py-0.5 pr-2 text-left text-sm ${indent}`}
        title={row.comment ?? undefined}
        onClick={() => onToggle(row.id)}
      >
        <Chevron expanded={row.expanded} />
        {label}
      </button>
    );
  }

  if (row.kind === "routine") {
    return (
      <button
        type="button"
        className={`hover:bg-base-200 flex w-full min-w-0 cursor-pointer items-baseline gap-2 py-0.5 pr-2 text-left text-sm ${indent}`}
        title={`Open ${row.schema}.${row.name}(${row.arguments})${row.comment ? `\n\n${row.comment}` : ""}`}
        onClick={() => onOpenRoutine(row.schema, row.name, row.arguments)}
      >
        <span className={NAME}>{row.name}</span>
        <span className="text-faint truncate text-xs">
          ({row.arguments})
          {row.routineKind === "function" ? "" : ` ${ROUTINE_LABELS[row.routineKind]}`}
        </span>
      </button>
    );
  }

  // A folder or a shard group only expands, and so does a schema but for the
  // button at its end. A table's row is two controls: the chevron shows its
  // columns, and the name opens the table.
  if (row.kind === "schema" || row.kind === "folder" || row.kind === "shards") {
    const [name, beside] =
      row.kind === "schema"
        ? [row.name, String(row.items)]
        : row.kind === "folder"
          ? [row.title, String(row.count)]
          : [`${row.prefix}_*`, `${row.shards} shard${row.shards === 1 ? "" : "s"}`];
    const toggle = (
      <button
        type="button"
        aria-expanded={row.expanded}
        className={`hover:bg-base-200 flex w-full min-w-0 cursor-pointer items-baseline gap-1 py-0.5 pr-2 text-left text-sm ${row.kind === "schema" ? "font-medium" : ""} ${indent}`}
        onClick={() => onToggle(row.id)}
      >
        <Chevron expanded={row.expanded} />
        <span className={NAME}>{name}</span>
        <span className="text-faint shrink-0 text-xs">{beside}</span>
      </button>
    );
    if (row.kind !== "schema" || !onOpenDiagram) return toggle;
    return (
      <>
        {toggle}
        <button
          type="button"
          className="btn btn-ghost btn-xs btn-square text-faint mr-1 shrink-0"
          aria-label={`Draw ${row.name} as a diagram`}
          title="Draw its tables and foreign keys"
          onClick={() => onOpenDiagram(row.name)}
        >
          <Workflow className="size-3.5" />
        </button>
      </>
    );
  }

  return (
    <span
      className={`hover:bg-base-200 flex w-full items-baseline gap-1 py-0.5 pr-2 text-sm ${indent}`}
    >
      <button
        type="button"
        aria-expanded={row.expanded}
        aria-label={`${row.expanded ? "Collapse" : "Expand"} ${row.name}`}
        className="flex cursor-pointer self-center"
        onClick={() => onToggle(row.id)}
      >
        <Chevron expanded={row.expanded} />
      </button>
      <button
        type="button"
        className="flex min-w-0 grow cursor-pointer items-baseline gap-2 text-left"
        title={`Open ${row.schema}.${row.name}${row.comment ? `\n\n${row.comment}` : ""}`}
        onClick={() => onOpenTable(row.schema, row.name)}
      >
        <span className={NAME}>{row.name}</span>
        <span className="text-faint shrink-0 text-xs">{KIND_LABELS[row.tableKind]}</span>
      </button>
    </span>
  );
}

/** Out of sight until the row is pointed at, unless it says the column is hidden. */
function HideFromAgents({ connectionId, ...column }: { connectionId: string } & HiddenColumn) {
  const { show } = useToast();
  const columns = useHiddenColumns(connectionId);
  const set = useSetHidden(connectionId);
  if (!columns.data) return null;
  const hidden = columns.data.some(
    (other) =>
      other.schema === column.schema &&
      other.table === column.table &&
      other.column === column.column,
  );
  const Icon = hidden ? EyeOff : Eye;

  return (
    <button
      type="button"
      className={`btn btn-ghost btn-xs btn-square mr-1 shrink-0 ${hidden ? "text-warning" : "text-faint opacity-0 group-hover:opacity-100 focus-visible:opacity-100"}`}
      aria-label={`Hide ${column.column} from agents`}
      aria-pressed={hidden}
      title={hidden ? "Hidden from agents. Click to show it to them" : "Hide from agents"}
      disabled={set.isPending}
      onClick={() =>
        set.mutate(
          { column, hidden: !hidden },
          { onError: (error) => show(describeError(error), "error") },
        )
      }
    >
      <Icon className="size-3.5" />
    </button>
  );
}

function describeType(kind: UserTypeKind, base: string | null): string {
  if (kind === "domain") return `domain of ${base ?? "?"}`;
  if (kind === "range") return `range of ${base ?? "?"}`;
  return kind;
}

function Chevron({ expanded }: { expanded: boolean }) {
  return (
    <ChevronRight
      className={`text-faint size-3.5 shrink-0 self-center transition-transform ${expanded ? "rotate-90" : ""}`}
    />
  );
}

function Skeleton() {
  return (
    <div className="flex flex-col gap-2 p-2">
      {["one", "two", "three", "four"].map((row) => (
        <div key={row} className="skeleton h-5 w-full" />
      ))}
    </div>
  );
}
