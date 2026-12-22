import { describe, expect, it } from "vite-plus/test";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { SharedSummary } from "../../bindings/SharedSummary";
import { type Replies, renderApp, stubIpc } from "../../test/harness";
import { AgentAccess } from "./AgentAccess";

const shut = { enabled: false, token: "", port: 0 };
const open = { enabled: true, token: "a-secret-token", port: 41234 };

const shop: ConnectionRecord = {
  id: "id-1",
  label: "Shop",
  config: {
    kind: "postgres",
    host: "localhost",
    port: 5432,
    database: "shop",
    username: "reader",
  },
  command: null,
  command_while_selected: false,
  time_zone: null,
  production: false,
  open_to_agents: true,
  agent_scan_limit: null,
  created_at: "2026-09-20T00:00:00Z",
};

async function agents(replies: Replies) {
  const ipc = stubIpc(replies);
  const screen = await renderApp(<AgentAccess />);
  await screen.getByRole("button", { name: "Agents" }).click();
  return { ipc, screen };
}

describe("AgentAccess", () => {
  it("says nothing to hand over while it is shut", async () => {
    const { screen } = await agents({ agent_access: shut });

    // The dialog says what it is, rather than being announced as "dialog".
    await expect.element(screen.getByRole("dialog", { name: "Agents" })).toBeVisible();
    await expect.element(screen.getByText("Answer agents")).toBeVisible();
    expect(screen.getByLabelText("Token", { exact: true }).elements()).toEqual([]);
  });

  it("names the connections an agent would see, and only those", async () => {
    const { screen } = await agents({
      agent_access: shut,
      list_connections: [
        shop,
        { ...shop, id: "id-2", label: "Payroll", open_to_agents: false },
        { ...shop, id: "id-3", label: "Staging" },
      ],
    });

    await expect.element(screen.getByText(/^Open to agents: Shop, Staging\./)).toBeVisible();
  });

  it("says so when no connection is open", async () => {
    const { screen } = await agents({
      agent_access: open,
      list_connections: [{ ...shop, open_to_agents: false }],
    });

    await expect.element(screen.getByText(/^No connection is open to agents\./)).toBeVisible();
  });

  it("lists what an open connection hides, and shows it to agents again", async () => {
    let hidden = [{ schema: "public", table: "users", column: "email" }];
    const { ipc, screen } = await agents({
      agent_access: open,
      list_connections: [shop],
      hidden_columns: () => hidden,
      unhide_column: () => {
        hidden = [];
        return null;
      },
    });
    const line = screen.getByText("public.users.email");
    await expect.element(line).toBeVisible();

    await screen.getByRole("button", { name: "Show public.users.email to agents" }).click();

    await expect.element(line).not.toBeInTheDocument();
    expect(ipc.sent("unhide_column")).toEqual({
      connection_id: "id-1",
      column: { schema: "public", table: "users", column: "email" },
    });
  });

  it("names what is shared, and takes it back", async () => {
    let shared: SharedSummary | null = { connection_id: "id-1", rows: 2, columns: ["id", "total"] };
    const { ipc, screen } = await agents({
      agent_access: open,
      list_connections: [shop],
      shared_cells: () => shared,
      stop_sharing: () => {
        shared = null;
        return null;
      },
    });
    const line = screen.getByText("Shared with agents: 2 rows from Shop (id, total)");
    await expect.element(line).toBeVisible();

    await screen.getByRole("button", { name: "Stop sharing" }).click();

    await expect.element(line).not.toBeInTheDocument();
    expect(ipc.calls.some(({ command }) => command === "stop_sharing")).toBe(true);
  });

  it("opens the door and shows what to hand an agent", async () => {
    const { ipc, screen } = await agents({ agent_access: shut, set_agent_access: open });

    await screen.getByRole("checkbox").click();

    expect(ipc.sent("set_agent_access")).toEqual({ enabled: true });
    await expect
      .element(screen.getByLabelText("Address", { exact: true }))
      .toHaveValue("http://127.0.0.1:41234/mcp");
    await expect
      .element(screen.getByLabelText("Token", { exact: true }))
      .toHaveValue("a-secret-token");
  });

  it("shuts it again, and says what went wrong when it cannot", async () => {
    const { ipc, screen } = await agents({
      agent_access: open,
      set_agent_access: () => {
        throw { kind: "Shell", message: "no port for agents to reach" };
      },
    });

    await screen.getByRole("checkbox").click();

    expect(ipc.sent("set_agent_access")).toEqual({ enabled: false });
    await expect.element(screen.getByText("no port for agents to reach")).toBeVisible();
  });
});
