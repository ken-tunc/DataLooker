export const agentKeys = {
  all: ["agents"] as const,
  access: () => [...agentKeys.all, "access"] as const,
  shared: () => [...agentKeys.all, "shared"] as const,
};
