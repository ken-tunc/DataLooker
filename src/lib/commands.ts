import type { AddNoteInput } from "../bindings/AddNoteInput";
import type { InsertInput } from "../bindings/InsertInput";
import type { KeyCondition } from "../bindings/KeyCondition";
import type { PreviewRequest } from "../bindings/PreviewRequest";
import type { FillTemplateArgs } from "../bindings/FillTemplateArgs";
import type { SaveConnectionInput } from "../bindings/SaveConnectionInput";
import type { SavedTabs } from "../bindings/SavedTabs";
import type { SaveTemplateInput } from "../bindings/SaveTemplateInput";
import type { HiddenColumn } from "../bindings/HiddenColumn";
import type { SharedCells } from "../bindings/SharedCells";
import type { TableEdits } from "../bindings/TableEdits";
import { invoke } from "./invoke";

// What each command answers with is the Rust declaration's to say, so none of
// these names a return type: `invoke` reads it from the generated bindings.

export function listConnections() {
  return invoke("list_connections");
}

export function saveConnection(input: SaveConnectionInput) {
  return invoke("save_connection", input);
}

/** `connectionIds` is every connection, in the order the rail is to show them. */
export function reorderConnections(connectionIds: string[]) {
  return invoke("reorder_connections", { connection_ids: connectionIds });
}

export function deleteConnection(connectionId: string) {
  return invoke("delete_connection", { connection_id: connectionId });
}

/** Resolves to how long reaching the server took, in milliseconds. */
export function testConnection(connectionId: string) {
  return invoke("test_connection", { connection_id: connectionId });
}

/** `queryId` is the caller's handle on the running query — `cancelQuery` takes the same one. */
export function executeQuery(connectionId: string, sql: string, queryId: string) {
  return invoke("execute_query", { connection_id: connectionId, sql, query_id: queryId });
}

/** Asks for the plan; `analyze` carries the statement out, where it can change nothing. */
export function explainQuery(connectionId: string, sql: string, analyze: boolean, queryId: string) {
  return invoke("explain_query", {
    connection_id: connectionId,
    sql,
    analyze,
    query_id: queryId,
  });
}

/** Carries `sql` out and rolls it back, for the rows it would change. */
export function tryChange(connectionId: string, sql: string, queryId: string) {
  return invoke("try_change", { connection_id: connectionId, sql, query_id: queryId });
}

/** Of the reader's session, as the last statement on it left it. */
export function transactionState(connectionId: string) {
  return invoke("transaction_state", { connection_id: connectionId });
}

export function cancelQuery(queryId: string) {
  return invoke("cancel_query", { query_id: queryId });
}

/** What a BigQuery statement would scan, from a dry run that bills nothing. */
export function estimateQuery(connectionId: string, sql: string) {
  return invoke("estimate_query", { connection_id: connectionId, sql });
}

/** Needs no connection: the grammar is built in. */
export function checkSyntax(sql: string) {
  return invoke("check_syntax", { sql });
}

/** PostgreSQL's statements in `sql`; needs no connection either. */
export function splitStatements(sql: string) {
  return invoke("split_statements", { sql });
}

/** One PostgreSQL `INSERT` that puts the rows back; needs no connection either. */
export function insertStatement(input: InsertInput) {
  return invoke("insert_statement", input);
}

/** PostgreSQL's `WHERE` expression for the rows a foreign key leads to. */
export function keyFilter(conditions: KeyCondition[]) {
  return invoke("key_filter", { conditions });
}

/** What to ask the reader about before `sql` runs; empty when nothing is. */
export function statementRisks(connectionId: string, sql: string) {
  return invoke("statement_risks", { connection_id: connectionId, sql });
}

export function queryHistory(connectionId: string) {
  return invoke("query_history", { connection_id: connectionId });
}

/** The tabs the connection had open when it was last saved; none if never. */
export function savedTabs(connectionId: string) {
  return invoke("saved_tabs", { connection_id: connectionId });
}

/** Replaces what was kept, so a tab closed since stays closed. */
export function saveTabs(connectionId: string, tabs: SavedTabs) {
  return invoke("save_tabs", { connection_id: connectionId, tabs });
}

export function listTemplates() {
  return invoke("list_templates");
}

/** Resolves to the template's id. */
export function saveTemplate(input: SaveTemplateInput) {
  return invoke("save_template", input);
}

export function deleteTemplate(templateId: string) {
  return invoke("delete_template", { template_id: templateId });
}

/** Writes the values into the template's blanks. Nothing runs. */
export function fillTemplate(args: FillTemplateArgs) {
  return invoke("fill_template", args);
}

/** Every connection's, with the suggestions that wait on the reader. */
export function listNotes() {
  return invoke("list_notes");
}

/** Resolves to the note's id. */
export function addNote(input: AddNoteInput) {
  return invoke("add_note", input);
}

/** Approves the note, worded as `note`. */
export function keepNote(noteId: string, note: string) {
  return invoke("keep_note", { note_id: noteId, note });
}

export function deleteNote(noteId: string) {
  return invoke("delete_note", { note_id: noteId });
}

/** Schemas and their tables, without columns. */
export function schemaTree(connectionId: string) {
  return invoke("schema_tree", { connection_id: connectionId });
}

/** The patterns naming the tables the tree leaves out, one a line. */
export function hiddenTables(connectionId: string) {
  return invoke("hidden_tables", { connection_id: connectionId });
}

export function setHiddenTables(connectionId: string, patterns: string) {
  return invoke("set_hidden_tables", { connection_id: connectionId, patterns });
}

/** A schema's tables and the foreign keys that join them. PostgreSQL only. */
export function schemaDiagram(connectionId: string, schema: string) {
  return invoke("schema_diagram", { connection_id: connectionId, schema });
}

export function tableColumns(connectionId: string, schema: string, table: string) {
  return invoke("table_columns", { connection_id: connectionId, schema, table });
}

/** Empty on BigQuery, which keeps no indexes. */
export function tableIndexes(connectionId: string, schema: string, table: string) {
  return invoke("table_indexes", { connection_id: connectionId, schema, table });
}

/** The foreign keys the table holds and those that name it. PostgreSQL only. */
export function tableKeys(connectionId: string, schema: string, table: string) {
  return invoke("table_keys", { connection_id: connectionId, schema, table });
}

export function tableDefinition(connectionId: string, schema: string, table: string) {
  return invoke("table_definition", { connection_id: connectionId, schema, table });
}

/** `args` is the routine's arguments as the tree lists them, naming one overload. */
export function routineDefinition(
  connectionId: string,
  schema: string,
  name: string,
  args: string,
) {
  return invoke("routine_definition", {
    connection_id: connectionId,
    schema,
    name,
    arguments: args,
  });
}

/** It runs until it is stopped, it fails, or the app quits. */
export function runConnectionCommand(connectionId: string) {
  return invoke("run_connection_command", { connection_id: connectionId });
}

export function stopConnectionCommand(connectionId: string) {
  return invoke("stop_connection_command", { connection_id: connectionId });
}

export function runningConnectionCommands() {
  return invoke("running_connection_commands");
}

/** Resolves to the server's capabilities. */
export function startLanguageServer(connectionId: string) {
  return invoke("start_language_server", { connection_id: connectionId });
}

export function sendToLanguageServer(connectionId: string, message: string) {
  return invoke("send_to_language_server", { connection_id: connectionId, message });
}

export function stopLanguageServer(connectionId: string) {
  return invoke("stop_language_server", { connection_id: connectionId });
}

/** `cursor` is a UTF-16 offset. BigQuery only; PostgreSQL has a language server. */
export function complete(connectionId: string, text: string, cursor: number) {
  return invoke("complete", { connection_id: connectionId, text, cursor });
}

export function languageServerState(connectionId: string) {
  return invoke("language_server_state", { connection_id: connectionId });
}

export function installLanguageServer(connectionId: string) {
  return invoke("install_language_server", { connection_id: connectionId });
}

export function agentAccess() {
  return invoke("agent_access");
}

export function setAgentAccess(enabled: boolean) {
  return invoke("set_agent_access", { enabled });
}

export function hiddenColumns(connectionId: string) {
  return invoke("hidden_columns", { connection_id: connectionId });
}

/** Keeps a column's values from agents, and takes back what was shared of its connection. */
export function hideColumn(connectionId: string, column: HiddenColumn) {
  return invoke("hide_column", { connection_id: connectionId, column });
}

export function unhideColumn(connectionId: string, column: HiddenColumn) {
  return invoke("unhide_column", { connection_id: connectionId, column });
}

/** Lets agents read these cells, in place of any shared before. */
export function shareCells(cells: SharedCells) {
  return invoke("share_cells", cells);
}

/** What agents can read of the reader's screen now, or null. */
export function sharedCells() {
  return invoke("shared_cells");
}

export function stopSharing() {
  return invoke("stop_sharing");
}

export function previewTable(request: PreviewRequest) {
  return invoke("preview_table", request);
}

export function previewCost(request: PreviewRequest) {
  return invoke("preview_cost", request);
}

export function tableShape(connectionId: string, schema: string, table: string) {
  return invoke("table_shape", { connection_id: connectionId, schema, table });
}

/** Resolves to how many rows changed, which is every update or none. */
export function commitTableEdits(edits: TableEdits) {
  return invoke("commit_table_edits", edits);
}

/**
 * Asks where to save `contents` and writes it there. Resolves to the file's
 * name, or to null when the reader cancelled.
 */
export function saveTextFile(name: string, extension: string, contents: string) {
  return invoke("save_text_file", { name, extension, contents });
}
