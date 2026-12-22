import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { FillTemplateArgs } from "../../bindings/FillTemplateArgs";
import { deleteTemplate, fillTemplate, listTemplates, saveTemplate } from "../../lib/commands";
import { templateKeys } from "./keys";

export function useTemplates() {
  return useQuery({ queryKey: templateKeys.all, queryFn: listTemplates });
}

export function useSaveTemplate() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: saveTemplate,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: templateKeys.all }),
  });
}

export function useDeleteTemplate() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: deleteTemplate,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: templateKeys.all }),
  });
}

/** The statement as it would be with these values, kept on screen while the next is asked for. */
export function useFilledTemplate(args: FillTemplateArgs) {
  return useQuery({
    queryKey: templateKeys.filled(args),
    queryFn: () => fillTemplate(args),
    placeholderData: keepPreviousData,
  });
}

/** Asked again on the way out, since the one on screen may be a value behind. */
export function useFillTemplate() {
  return useMutation({ mutationFn: fillTemplate });
}
