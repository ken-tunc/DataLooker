import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  deleteConnection,
  listConnections,
  reorderConnections,
  saveConnection,
  testConnection,
} from "../../lib/commands";
import { noteKeys } from "../notes/keys";
import { schemaKeys } from "../schema-tree/keys";
import { transactionKeys } from "../transaction/keys";
import type { DriverKind } from "./driver";
import { connectionKeys } from "./keys";

export function useConnections() {
  return useQuery({ queryKey: connectionKeys.list(), queryFn: listConnections });
}

/** The IANA zone a connection's points in time are shown in. */
export function useTimeZone(connectionId: string): string {
  return useConnections().data?.find(({ id }) => id === connectionId)?.time_zone ?? "UTC";
}

/** Unknown until the list has arrived. */
export function useDriver(connectionId: string): DriverKind | undefined {
  return useConnections().data?.find(({ id }) => id === connectionId)?.config.kind;
}

export function useProduction(connectionId: string): boolean {
  return useConnections().data?.find(({ id }) => id === connectionId)?.production ?? false;
}

export function useSaveConnection() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: saveConnection,
    // What a connection holds is read as the connection was, and a save can
    // point it at another database or give it other credentials. Its session
    // is closed, and whatever transaction it held with it.
    onSuccess: (id) =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: connectionKeys.all }),
        queryClient.invalidateQueries({ queryKey: schemaKeys.of(id) }),
        queryClient.invalidateQueries({ queryKey: transactionKeys.of(id) }),
      ]),
  });
}

/** Moves the rail at once rather than after the round trip, and back if the write fails. */
export function useReorderConnections() {
  const queryClient = useQueryClient();
  const key = connectionKeys.list();
  const mutationKey = [...connectionKeys.all, "reorder"];
  return useMutation({
    mutationKey,
    // Each order is whole, so an older one landing last would undo a newer one.
    scope: { id: "reorder-connections" },
    mutationFn: reorderConnections,
    onMutate: async (ids) => {
      await queryClient.cancelQueries({ queryKey: key });
      const before = queryClient.getQueryData<ConnectionRecord[]>(key);
      // As the backend does: one left out stays after those named.
      const rank = (id: string) => (ids.includes(id) ? ids.indexOf(id) : ids.length);
      queryClient.setQueryData<ConnectionRecord[]>(
        key,
        (records) => records && [...records].sort((a, b) => rank(a.id) - rank(b.id)),
      );
      return { before };
    },
    onError: (_error, _ids, context) => queryClient.setQueryData(key, context?.before),
    // Reading back while a later move is still on its way would show the tiles jump back.
    onSettled: () =>
      queryClient.isMutating({ mutationKey }) === 1
        ? queryClient.invalidateQueries({ queryKey: connectionKeys.all })
        : undefined,
  });
}

export function useDeleteConnection() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: deleteConnection,
    onSuccess: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: connectionKeys.all }),
        // A connection's notes are deleted with it.
        queryClient.invalidateQueries({ queryKey: noteKeys.all }),
      ]),
  });
}

export function useTestConnection() {
  return useMutation({ mutationFn: testConnection });
}
