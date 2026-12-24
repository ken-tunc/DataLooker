import type { ConnectionRecord } from "../bindings/ConnectionRecord";

/** What a test changes about a connection is what it is about; the rest is here. */
export const savedPostgres: ConnectionRecord = {
  id: "id-1",
  label: "Local",
  config: {
    kind: "postgres",
    host: "localhost",
    port: 5432,
    database: "datalooker",
    username: "admin",
  },
  command: null,
  command_while_selected: false,
  time_zone: null,
  production: false,
  open_to_agents: false,
  agent_scan_limit: null,
};

export const savedBigQuery: ConnectionRecord = {
  ...savedPostgres,
  label: "Warehouse",
  config: { kind: "bigquery", project_id: "shop", location: "US", credentials: { source: "adc" } },
};
