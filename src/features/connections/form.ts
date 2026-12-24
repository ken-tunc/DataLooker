import type { BigQueryCredentials } from "../../bindings/BigQueryCredentials";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import type { SaveConnectionInput } from "../../bindings/SaveConnectionInput";
import type { DriverKind } from "./driver";

export type FormMode = "new" | "edit" | "duplicate";

/** Every driver's fields at once, so switching drivers and back keeps what was typed. */
export type ConnectionFormValues = {
  label: string;
  kind: DriverKind;
  host: string;
  port: string;
  database: string;
  username: string;
  project: string;
  location: string;
  credentials: BigQueryCredentials["source"];
  /** gcloud's account to sign in as; blank for its active one. */
  account: string;
  secret: string;
  command: string;
  commandWhileSelected: boolean;
  timeZone: string;
  production: boolean;
  openToAgents: boolean;
  /** In GiB, for BigQuery alone; blank for no limit. */
  agentScanLimit: string;
};

export type FieldErrors = Partial<Record<keyof ConnectionFormValues, string>>;

/** The fields that must hold something besides spaces. */
type RequiredField = "label" | "host" | "database" | "username" | "project" | "location";

export const EMPTY_FORM: ConnectionFormValues = {
  label: "",
  kind: "postgres",
  host: "localhost",
  port: "5432",
  database: "",
  username: "",
  project: "",
  // BigQuery's default.
  location: "US",
  // What `bq` signs in with, so a project `bq` reads is one this reads.
  credentials: "gcloud",
  account: "",
  secret: "",
  command: "",
  commandWhileSelected: false,
  timeZone: "",
  production: false,
  openToAgents: false,
  agentScanLimit: "",
};

export type ParseResult =
  | { ok: true; input: SaveConnectionInput }
  | { ok: false; errors: FieldErrors };

/**
 * A PostgreSQL edit may leave the password blank to keep the stored one,
 * unless it changes the driver, since a BigQuery connection stores none. A new
 * or duplicated one must carry one. BigQuery signs in with the reader's own
 * credentials and sends no secret. Only the picked driver's fields are read.
 */
export function parseConnectionForm(
  values: ConnectionFormValues,
  mode: FormMode,
  source: ConnectionRecord | null,
): ParseResult {
  const errors: FieldErrors = {};
  function required(field: RequiredField, name: string): string {
    const value = values[field].trim();
    if (value === "") errors[field] = `${name} is required`;
    return value;
  }

  const label = required("label", "Label");
  let config: SaveConnectionInput["config"];
  let secret: string | null = null;
  let scanLimit: number | null = null;
  if (values.kind === "postgres") {
    const port = readPort(values.port);
    if (typeof port === "string") errors.port = port;
    const stored = mode === "edit" && source?.config.kind === "postgres";
    if (values.secret !== "") secret = values.secret;
    else if (!stored) errors.secret = "Password is required";
    config = {
      kind: "postgres",
      host: required("host", "Host"),
      port: typeof port === "number" ? port : 0,
      database: required("database", "Database"),
      username: required("username", "Username"),
    };
  } else {
    const limit = readScanLimit(values.agentScanLimit);
    if (typeof limit === "string") errors.agentScanLimit = limit;
    else scanLimit = limit;
    const account = values.account.trim();
    config = {
      kind: "bigquery",
      project_id: required("project", "Project"),
      location: required("location", "Location"),
      credentials:
        values.credentials === "adc"
          ? { source: "adc" }
          : { source: "gcloud", account: account === "" ? null : account },
    };
  }
  if (Object.keys(errors).length > 0) return { ok: false, errors };

  // Unchecked: the shell is what reads it.
  const command = values.command.trim();
  return {
    ok: true,
    input: {
      id: mode === "edit" ? (source?.id ?? null) : null,
      label,
      config,
      secret,
      command: command === "" ? null : command,
      command_while_selected: values.commandWhileSelected,
      // Picked from the zones the webview knows, or blank for UTC.
      time_zone: values.timeZone === "" ? null : values.timeZone,
      production: values.production,
      open_to_agents: values.openToAgents,
      agent_scan_limit: scanLimit,
    },
  };
}

/** The port, or what is wrong with it. */
function readPort(text: string): number | string {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return "Port must be a whole number";
  const port = Number(trimmed);
  return port >= 1 && port <= 65535 ? port : "Port must be between 1 and 65535";
}

const GIB = 1024 ** 3;

/** The limit in bytes, null for none, or what is wrong with it. */
function readScanLimit(text: string): number | null | string {
  const trimmed = text.trim();
  if (trimmed === "") return null;
  const bytes = Math.round(Number(trimmed) * GIB);
  // Also what refuses a NaN.
  if (!(bytes > 0)) return "Limit must be a number above 0, or blank for none";
  return Number.isSafeInteger(bytes) ? bytes : "Limit is too large";
}

/** The shortest number that reads back as the same bytes, which is what was typed. */
function writeScanLimit(bytes: number | null): string {
  if (bytes === null) return "";
  let digits = 1;
  while (digits < 17 && readScanLimit((bytes / GIB).toPrecision(digits)) !== bytes) digits += 1;
  return String(Number((bytes / GIB).toPrecision(digits)));
}

export function formValuesFrom(record: ConnectionRecord, mode: FormMode): ConnectionFormValues {
  const config = record.config;
  return {
    ...EMPTY_FORM,
    label: mode === "duplicate" ? `${record.label} copy` : record.label,
    kind: config.kind,
    command: record.command ?? "",
    commandWhileSelected: record.command_while_selected,
    // UTC is the blank choice, however it was stored.
    timeZone: record.time_zone === "UTC" ? "" : (record.time_zone ?? ""),
    // A copy of production is production until the reader says otherwise.
    production: record.production,
    // Opened knowingly, connection by connection: a copy may reach another database.
    openToAgents: mode === "edit" && record.open_to_agents,
    agentScanLimit: writeScanLimit(record.agent_scan_limit),
    ...(config.kind === "postgres"
      ? {
          host: config.host,
          port: String(config.port),
          database: config.database,
          username: config.username,
        }
      : {
          project: config.project_id,
          location: config.location,
          credentials: config.credentials.source,
          account: config.credentials.source === "gcloud" ? (config.credentials.account ?? "") : "",
        }),
  };
}

if (import.meta.vitest) {
  const { describe, expect, it } = import.meta.vitest;
  const fc = await import("fast-check");

  const record: ConnectionRecord = {
    id: "id-1",
    label: "Local",
    config: {
      kind: "postgres",
      host: "db.example.com",
      port: 6543,
      database: "datalooker",
      username: "admin",
    },
    command: "ssh -L 5432:db:5432 bastion",
    command_while_selected: true,
    time_zone: "Asia/Tokyo",
    production: true,
    open_to_agents: true,
    agent_scan_limit: null,
    created_at: "2026-09-20T00:00:00Z",
  };

  const valid: ConnectionFormValues = {
    ...EMPTY_FORM,
    label: "Local",
    database: "datalooker",
    username: "admin",
    secret: "hunter2",
  };

  const bq: ConnectionFormValues = {
    ...EMPTY_FORM,
    kind: "bigquery",
    label: "Warehouse",
    project: "looking",
    location: "asia-northeast1",
    credentials: "adc",
  };

  describe("parseConnectionForm", () => {
    it("builds the command input, trimming and parsing the port", () => {
      const result = parseConnectionForm({ ...valid, label: "  Local  " }, "new", null);
      expect(result).toEqual({
        ok: true,
        input: {
          id: null,
          label: "Local",
          config: {
            kind: "postgres",
            host: "localhost",
            port: 5432,
            database: "datalooker",
            username: "admin",
          },
          secret: "hunter2",
          command: null,
          command_while_selected: false,
          time_zone: null,
          production: false,
          open_to_agents: false,
          agent_scan_limit: null,
        },
      });
    });

    it("builds a BigQuery connection from the fields that driver has", () => {
      const result = parseConnectionForm(bq, "new", null);
      expect(result.ok && result.input.config).toEqual({
        kind: "bigquery",
        project_id: "looking",
        location: "asia-northeast1",
        credentials: { source: "adc" },
      });
    });

    it("signs in as the gcloud account named, or gcloud's active one when blank", () => {
      const named = parseConnectionForm(
        { ...bq, credentials: "gcloud", account: " reader@example.com " },
        "new",
        null,
      );
      const active = parseConnectionForm(
        { ...bq, credentials: "gcloud", account: "  " },
        "new",
        null,
      );
      expect(named.ok && named.input.config).toMatchObject({
        credentials: { source: "gcloud", account: "reader@example.com" },
      });
      expect(active.ok && active.input.config).toMatchObject({
        credentials: { source: "gcloud", account: null },
      });
    });

    it("drops an account typed before switching to Application Default Credentials", () => {
      const result = parseConnectionForm({ ...bq, account: "reader@example.com" }, "new", null);
      expect(result.ok && result.input.config).toMatchObject({ credentials: { source: "adc" } });
    });

    it("sends no secret for BigQuery, even one typed before switching to it", () => {
      const result = parseConnectionForm({ ...bq, secret: "hunter2" }, "new", null);
      expect(result.ok && result.input.secret).toBeNull();
    });

    it("reads only the driver that was picked", () => {
      // The PostgreSQL fields are empty here, and say nothing about a
      // connection that is not one.
      const result = parseConnectionForm({ ...bq, host: "", database: "" }, "new", null);
      expect(result.ok).toBe(true);

      const other = parseConnectionForm({ ...valid, project: "", location: "" }, "new", null);
      expect(other.ok).toBe(true);
    });

    it("asks a new PostgreSQL connection for its password", () => {
      const password = parseConnectionForm({ ...valid, secret: "" }, "new", null);
      expect(!password.ok && password.errors.secret).toBe("Password is required");
    });

    it("keeps the id when editing, and drops it when duplicating", () => {
      const edit = parseConnectionForm(valid, "edit", record);
      const duplicate = parseConnectionForm(valid, "duplicate", record);
      expect(edit.ok && edit.input.id).toBe("id-1");
      expect(duplicate.ok && duplicate.input.id).toBeNull();
    });

    it("sends no secret when an edit leaves it blank", () => {
      const result = parseConnectionForm({ ...valid, secret: "" }, "edit", record);
      expect(result.ok && result.input.secret).toBeNull();
    });

    it("asks for a password when an edit makes a BigQuery connection PostgreSQL", () => {
      // A BigQuery connection has no password stored to keep.
      const warehouse: ConnectionRecord = {
        ...record,
        config: {
          kind: "bigquery",
          project_id: "looking",
          location: "US",
          credentials: { source: "adc" },
        },
      };
      const result = parseConnectionForm({ ...valid, secret: "" }, "edit", warehouse);
      expect(!result.ok && result.errors.secret).toBe("Password is required");
    });

    it("reports one message per blank field", () => {
      const result = parseConnectionForm({ ...valid, label: "  ", database: "" }, "new", null);
      expect(!result.ok && result.errors).toEqual({
        label: "Label is required",
        database: "Database is required",
      });
      const host = parseConnectionForm({ ...valid, host: " ", username: "" }, "new", null);
      expect(!host.ok && host.errors).toEqual({
        host: "Host is required",
        username: "Username is required",
      });
      const warehouse = parseConnectionForm({ ...bq, project: "", location: " " }, "new", null);
      expect(!warehouse.ok && warehouse.errors).toEqual({
        project: "Project is required",
        location: "Location is required",
      });
    });

    it("sends a command of nothing at all as no command", () => {
      const blank = parseConnectionForm({ ...valid, command: "   " }, "new", null);
      const given = parseConnectionForm({ ...valid, command: " ssh -N host " }, "new", null);
      expect(blank.ok && blank.input.command).toBeNull();
      expect(given.ok && given.input.command).toBe("ssh -N host");
    });

    it("sends a zone left at UTC as no zone", () => {
      const utc = parseConnectionForm(valid, "new", null);
      const tokyo = parseConnectionForm({ ...valid, timeZone: "Asia/Tokyo" }, "new", null);
      expect(utc.ok && utc.input.time_zone).toBeNull();
      expect(tokyo.ok && tokyo.input.time_zone).toBe("Asia/Tokyo");
    });

    it("reads the agents' limit in GiB, and shows it again as it was typed", () => {
      for (const typed of ["100", "0.1", "2.5"]) {
        const result = parseConnectionForm({ ...bq, agentScanLimit: ` ${typed} ` }, "new", null);
        const limit = result.ok ? result.input.agent_scan_limit : null;
        expect(limit).toBe(Math.round(Number(typed) * 1024 ** 3));
        expect(formValuesFrom({ ...record, agent_scan_limit: limit }, "edit").agentScanLimit).toBe(
          typed,
        );
      }
      const blank = parseConnectionForm({ ...bq, agentScanLimit: " " }, "new", null);
      expect(blank.ok && blank.input.agent_scan_limit).toBeNull();
    });

    it("saves any limit again as the bytes it was, when nothing was typed", async () => {
      const bytes = fc.integer({ min: 1, max: Number.MAX_SAFE_INTEGER });
      await fc.assert(
        fc.property(bytes, (limit) => {
          const { agentScanLimit } = formValuesFrom({ ...record, agent_scan_limit: limit }, "edit");
          const result = parseConnectionForm({ ...bq, agentScanLimit }, "new", null);
          expect(result.ok && result.input.agent_scan_limit).toBe(limit);
        }),
      );
    });

    it.each(["0", "-1", "ten", "1e300"])("rejects the limit %o", (agentScanLimit) => {
      const result = parseConnectionForm({ ...bq, agentScanLimit }, "new", null);
      expect(!result.ok && result.errors.agentScanLimit).toBeTruthy();
    });

    it("sends no limit for PostgreSQL, whatever was typed before switching to it", () => {
      const result = parseConnectionForm({ ...valid, agentScanLimit: "ten" }, "new", null);
      expect(result.ok && result.input.agent_scan_limit).toBeNull();
    });

    it.each([" 1 ", "65535"])("accepts the port %o", (port) => {
      const result = parseConnectionForm({ ...valid, port }, "new", null);
      expect(result.ok && result.input.config).toMatchObject({ port: Number(port) });
    });

    it.each(["0", "65536", "abc", "", "1a", "a1", "5432.5"])("rejects the port %o", (port) => {
      const result = parseConnectionForm({ ...valid, port }, "new", null);
      expect(!result.ok && result.errors.port).toBeTruthy();
    });
  });

  describe("formValuesFrom", () => {
    it("marks a duplicate in its label and never carries a secret over", () => {
      expect(formValuesFrom(record, "duplicate")).toEqual({
        ...EMPTY_FORM,
        label: "Local copy",
        host: "db.example.com",
        port: "6543",
        database: "datalooker",
        username: "admin",
        command: "ssh -L 5432:db:5432 bastion",
        commandWhileSelected: true,
        timeZone: "Asia/Tokyo",
        production: true,
        openToAgents: false,
      });
      expect(formValuesFrom(record, "edit").label).toBe("Local");
    });

    it("keeps a connection open to agents when edited", () => {
      expect(formValuesFrom(record, "edit").openToAgents).toBe(true);
    });

    it("shows a stored UTC as the blank choice it is", () => {
      expect(formValuesFrom({ ...record, time_zone: "UTC" }, "edit").timeZone).toBe("");
    });

    it("fills the fields of whichever driver the connection is", () => {
      const warehouse = formValuesFrom(
        {
          ...record,
          config: {
            kind: "bigquery",
            project_id: "looking",
            location: "EU",
            credentials: { source: "gcloud", account: "reader@example.com" },
          },
          command: null,
          time_zone: null,
          production: false,
          open_to_agents: false,
          agent_scan_limit: null,
        },
        "edit",
      );
      expect(warehouse).toMatchObject({
        kind: "bigquery",
        project: "looking",
        location: "EU",
        credentials: "gcloud",
        account: "reader@example.com",
      });
      // The other driver's fields are left where a new connection starts.
      expect(warehouse.host).toBe(EMPTY_FORM.host);
    });
  });
}
