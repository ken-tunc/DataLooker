import { useQuery } from "@tanstack/react-query";
import { useRef, useState } from "react";
import type { SchemaDiagram } from "../../bindings/SchemaDiagram";
import { useToast } from "../../components/useToast";
import { saveTextFile, schemaDiagram } from "../../lib/commands";
import { describeError } from "../../lib/invoke";
import { schemaKeys } from "../schema-tree/keys";
import { narrowed, type Shows } from "./diagram";
import { DiagramGraph } from "./DiagramGraph";
import { layout } from "./layout";
import { toMermaid } from "./mermaid";
import { toSvg } from "./svg";

type Props = {
  connectionId: string;
  schema: string;
  /** Off screen, the schema is neither read nor read again. */
  hidden: boolean;
  onOpenTable: (schema: string, table: string) => void;
};

export function SchemaDiagramPane({ connectionId, schema, hidden, onOpenTable }: Props) {
  const [shows, setShows] = useState<Shows>({ keysOnly: false, unrelated: true });
  const diagram = useQuery({
    enabled: !hidden,
    // Under the schema's key, so that reloading the tree reads it again.
    queryKey: schemaKeys.diagram(connectionId, schema),
    queryFn: () => schemaDiagram(connectionId, schema),
    staleTime: 5 * 60_000,
  });

  return (
    <div className={`flex min-h-0 flex-1 flex-col gap-2 p-3 ${hidden ? "hidden" : ""}`}>
      {diagram.isPending && <p className="text-faint text-sm">Reading the schema…</p>}
      {diagram.isError && (
        <div role="alert" className="alert alert-soft alert-error">
          <span className="font-mono text-sm">{describeError(diagram.error)}</span>
          <button type="button" className="btn btn-xs" onClick={() => void diagram.refetch()}>
            Retry
          </button>
        </div>
      )}
      {diagram.data && (
        <Drawn
          diagram={diagram.data}
          schema={schema}
          shows={shows}
          onShow={(change) => setShows((current) => ({ ...current, ...change }))}
          onOpenTable={onOpenTable}
        />
      )}
    </div>
  );
}

const counted = (count: number, one: string) => `${count} ${one}${count === 1 ? "" : "s"}`;

function Drawn({
  diagram,
  schema,
  shows,
  onShow,
  onOpenTable,
}: {
  diagram: SchemaDiagram;
  schema: string;
  shows: Shows;
  onShow: (change: Partial<Shows>) => void;
  onOpenTable: Props["onOpenTable"];
}) {
  const { show } = useToast();
  const drawing = useRef<SVGGElement>(null);
  const shown = narrowed(diagram, shows);
  const placed = layout(shown, schema);
  const empty = shown.tables.length === 0;

  function copyMermaid() {
    navigator.clipboard.writeText(toMermaid(shown)).then(
      () => show("Copied the diagram as Mermaid.", "success"),
      (error: unknown) => show(`Not copied: ${describeError(error)}`, "error"),
    );
  }

  async function saveSvg() {
    if (!drawing.current) return;
    try {
      const file = await saveTextFile(`${schema} diagram`, "svg", toSvg(drawing.current, placed));
      if (file !== null) show(`Saved the diagram to ${file}.`, "success");
    } catch (error) {
      show(`The diagram was not saved: ${describeError(error)}`, "error");
    }
  }

  return (
    <>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <span className="min-w-0 truncate font-medium">{schema}</span>
        <span className="text-muted shrink-0 text-sm">
          {counted(shown.tables.length, "table")} ·{" "}
          {counted(shown.foreign_keys.length, "foreign key")}
        </span>
        <div className="ml-auto flex flex-wrap items-center justify-end gap-x-3 gap-y-2">
          <Toggle
            label="Keys only"
            on={shows.keysOnly}
            onChange={(keysOnly) => onShow({ keysOnly })}
          />
          <Toggle
            label="Unrelated tables"
            on={shows.unrelated}
            onChange={(unrelated) => onShow({ unrelated })}
          />
          <button type="button" className="btn btn-sm" disabled={empty} onClick={copyMermaid}>
            Copy as Mermaid
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={empty}
            onClick={() => void saveSvg()}
          >
            Save as SVG…
          </button>
        </div>
      </div>
      {empty ? (
        <p className="text-faint text-sm">
          {diagram.tables.length === 0
            ? "This schema has no tables."
            : "No foreign key joins the tables of this schema."}
        </p>
      ) : (
        <DiagramGraph
          // Narrowing arranges the tables anew, so where the reader had moved to
          // may hold nothing: it is fitted again.
          key={`${shows.keysOnly} ${shows.unrelated}`}
          layout={placed}
          schema={schema}
          onOpenTable={onOpenTable}
          drawing={drawing}
        />
      )}
    </>
  );
}

function Toggle({
  label,
  on,
  onChange,
}: {
  label: string;
  on: boolean;
  onChange: (on: boolean) => void;
}) {
  return (
    <label className="flex cursor-pointer items-center gap-2 text-sm">
      <input
        type="checkbox"
        className="toggle toggle-sm"
        checked={on}
        onChange={(event) => onChange(event.target.checked)}
      />
      {label}
    </label>
  );
}
