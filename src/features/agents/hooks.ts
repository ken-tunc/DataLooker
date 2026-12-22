import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { HiddenColumn } from "../../bindings/HiddenColumn";
import {
  agentAccess,
  hiddenColumns,
  hideColumn,
  setAgentAccess,
  sharedCells,
  stopSharing,
  unhideColumn,
} from "../../lib/commands";
import { agentKeys } from "./keys";

export function useAgentAccess() {
  return useQuery({ queryKey: agentKeys.access(), queryFn: agentAccess });
}

export function useSetAgentAccess() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: setAgentAccess,
    // What comes back is how it now stands, including the port the system
    // gave — which is what the reader hands to an agent.
    onSuccess: (access) => {
      queryClient.setQueryData(agentKeys.access(), access);
      // Shutting the door takes back what was shared.
      return queryClient.invalidateQueries({ queryKey: agentKeys.shared() });
    },
  });
}

export function useHiddenColumns(connectionId: string) {
  return useQuery({
    queryKey: agentKeys.hidden(connectionId),
    queryFn: () => hiddenColumns(connectionId),
    // Only this window changes it, and says so below.
    staleTime: Infinity,
  });
}

export function useSetHidden(connectionId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ column, hidden }: { column: HiddenColumn; hidden: boolean }) =>
      hidden ? hideColumn(connectionId, column) : unhideColumn(connectionId, column),
    onSuccess: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: agentKeys.hidden(connectionId) }),
        // Hiding a column takes back what was shared.
        queryClient.invalidateQueries({ queryKey: agentKeys.shared() }),
      ]),
  });
}

/** Never from the cache: editing a connection can take back what was shared. */
export function useSharedCells() {
  return useQuery({ queryKey: agentKeys.shared(), queryFn: sharedCells, staleTime: 0, gcTime: 0 });
}

export function useStopSharing() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: stopSharing,
    onSuccess: () => queryClient.setQueryData(agentKeys.shared(), null),
  });
}
