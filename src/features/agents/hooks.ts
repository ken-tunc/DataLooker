import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { agentAccess, setAgentAccess, sharedCells, stopSharing } from "../../lib/commands";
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
