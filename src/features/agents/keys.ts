export const agentKeys = {
  all: ["agents"] as const,
  access: () => [...agentKeys.all, "access"] as const,
  hidden: (connectionId: string) => [...agentKeys.all, "hidden", connectionId] as const,
  shared: () => [...agentKeys.all, "shared"] as const,
};
