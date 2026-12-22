import type { ShownRows } from "../../bindings/ShownRows";
import { EmptyState } from "../../components/EmptyState";
import { StatementRows } from "../query/StatementRows";

/**
 * Rows an agent opened for the reader, with what it says of them. The words
 * are the agent's and the rows the database's, read when the tab opened.
 */
export function ShownRowsPane({
  shown,
  hidden,
  onOpenQuery,
}: {
  shown: ShownRows;
  hidden: boolean;
  onOpenQuery: () => void;
}) {
  const { summary, sql, result, marks, connection_id } = shown;
  const count = `${result.rows.length} ${result.rows.length === 1 ? "row" : "rows"}`;

  return (
    <div className={`flex min-h-0 flex-1 flex-col gap-2 p-3 ${hidden ? "hidden" : ""}`}>
      {/* An agent may write a page, which must not push the rows out of sight. */}
      {summary !== null && (
        <p className="max-h-24 shrink-0 overflow-y-auto text-sm whitespace-pre-wrap">{summary}</p>
      )}
      <div className="flex shrink-0 items-center gap-3">
        <span className="text-muted min-w-0 grow truncate font-mono text-sm" title={sql}>
          {sql}
        </span>
        <span className="text-muted shrink-0 text-sm">
          {result.truncated ? `First ${count}` : count}
        </span>
        <button type="button" className="btn btn-sm shrink-0" onClick={onOpenQuery}>
          Open the query
        </button>
      </div>
      <div className="min-h-0 flex-1">
        {result.rows.length === 0 ? (
          <EmptyState>The query returned no rows.</EmptyState>
        ) : (
          <StatementRows
            result={result}
            connectionId={connection_id}
            statement={sql}
            marks={marks}
          />
        )}
      </div>
    </div>
  );
}
