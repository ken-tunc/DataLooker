import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  hiddenTables,
  schemaTree,
  setHiddenTables,
  tableColumns,
  tableIndexes,
} from "../../lib/commands";
import { describeError } from "../../lib/invoke";
import type { ColumnsState, IndexesState, NamedTable } from "./rows";
import { schemaKeys } from "./keys";
import { tableRowId } from "./rows";

/** A schema changes far less often than the rows in it. */
const STALE_TIME = 5 * 60_000;

/** The tree as a query, for whoever reads it outside a render. */
export const schemaTreeQuery = (connectionId: string) => ({
  queryKey: schemaKeys.tree(connectionId),
  queryFn: () => schemaTree(connectionId),
  staleTime: STALE_TIME,
});

export function useSchemaTree(connectionId: string) {
  return useQuery(schemaTreeQuery(connectionId));
}

export function useHiddenTables(connectionId: string) {
  return useQuery({
    queryKey: schemaKeys.hidden(connectionId),
    queryFn: () => hiddenTables(connectionId),
    // Only this window changes it, and says so below.
    staleTime: Infinity,
  });
}

export function useSetHiddenTables(connectionId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (patterns: string) => setHiddenTables(connectionId, patterns),
    onSuccess: (_, patterns) => queryClient.setQueryData(schemaKeys.hidden(connectionId), patterns),
  });
}

/** One query per table, so the cache answers wherever else it is opened. */
export function useColumnsOf(
  connectionId: string,
  tables: readonly NamedTable[],
): Map<string, ColumnsState> {
  // Combined inside `useQueries`, which hands back the same map until a result
  // changes: the tree is laid out again whenever it gets a new one, and the
  // window re-renders it on every keystroke in the editor.
  return useQueries({
    queries: tables.map(({ schema, table }) => ({
      queryKey: schemaKeys.columns(connectionId, schema, table),
      queryFn: () => tableColumns(connectionId, schema, table),
      staleTime: STALE_TIME,
    })),
    combine: (results) =>
      new Map(
        tables.map((named, at) => {
          const result = results[at];
          const state: ColumnsState =
            !result || result.isPending
              ? { status: "reading" }
              : result.isError
                ? { status: "failed", message: describeError(result.error) }
                : { status: "read", columns: result.data };
          return [tableRowId(named.schema, named.table), state];
        }),
      ),
  });
}

/** As `useColumnsOf`, for the indexes listed beside the columns. */
export function useIndexesOf(
  connectionId: string,
  tables: readonly NamedTable[],
): Map<string, IndexesState> {
  return useQueries({
    queries: tables.map(({ schema, table }) => ({
      queryKey: schemaKeys.indexes(connectionId, schema, table),
      queryFn: () => tableIndexes(connectionId, schema, table),
      staleTime: STALE_TIME,
    })),
    combine: (results) =>
      new Map(
        tables.map((named, at) => {
          const result = results[at];
          const state: IndexesState =
            !result || result.isPending
              ? { status: "reading" }
              : result.isError
                ? { status: "failed", message: describeError(result.error) }
                : { status: "read", indexes: result.data };
          return [tableRowId(named.schema, named.table), state];
        }),
      ),
  });
}

export function useRefreshSchemaTree(connectionId: string) {
  const queryClient = useQueryClient();
  return () => queryClient.invalidateQueries({ queryKey: schemaKeys.of(connectionId) });
}
