import type { FillTemplateArgs } from "../../bindings/FillTemplateArgs";

export const templateKeys = {
  all: ["templates"] as const,
  filled: (args: FillTemplateArgs) => [...templateKeys.all, "filled", args] as const,
};
