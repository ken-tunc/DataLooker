import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { addNote, deleteNote, keepNote, listNotes } from "../../lib/commands";
import { subscribe } from "../../lib/events";
import { noteKeys } from "./keys";

/** Every connection's, suggestions included. */
export function useNotes() {
  return useQuery({ queryKey: noteKeys.all, queryFn: listNotes });
}

/** Reads the notes again whenever an agent suggests one. */
export function useNotesFollowAgents() {
  const queryClient = useQueryClient();
  useEffect(
    () =>
      subscribe("agent:note", () => {
        void queryClient.invalidateQueries({ queryKey: noteKeys.all });
      }),
    [queryClient],
  );
}

function useNoteMutation<T>(mutationFn: (input: T) => Promise<unknown>) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: noteKeys.all }),
  });
}

export function useAddNote() {
  return useNoteMutation(addNote);
}

/** Approves a suggestion as it is worded here, or rewords a note already kept. */
export function useKeepNote() {
  return useNoteMutation(({ id, note }: { id: string; note: string }) => keepNote(id, note));
}

export function useDeleteNote() {
  return useNoteMutation(deleteNote);
}
