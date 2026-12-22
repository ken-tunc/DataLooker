import { useState } from "react";
import { ShownRowsPane } from "../agents/ShownRowsPane";
import { QueryTabPane } from "../query/QueryTabPane";
import { RoutinePane } from "../routine/RoutinePane";
import { SchemaDiagramPane } from "../schema-diagram/SchemaDiagramPane";
import { TablePreviewPane } from "../table-preview/TablePreviewPane";
import { DiscardChangesDialog } from "../tabs/DiscardChangesDialog";
import type { Tab } from "../tabs/tabs";
import { TabStrip } from "../tabs/TabStrip";
import type { TabsController } from "../tabs/useTabs";

type Props = {
  connectionId: string;
  tabs: TabsController;
  /**
   * A connection that is not in front keeps its workspace, hidden: what its
   * tabs hold — a result, an edit not yet saved — lives in the panes, and a
   * pane that unmounted would take it with it.
   */
  hidden: boolean;
  /** A name that could mean more than one table is handed to the palette. */
  onFindTable: (query: string) => void;
};

export function Workspace({ connectionId, tabs, hidden, onFindTable }: Props) {
  const [closing, setClosing] = useState<Tab | null>(null);
  const state = tabs.of(connectionId);
  if (!state) return null;

  function close(id: string) {
    const tab = state?.tabs.find((candidate) => candidate.id === id);
    if (tab?.kind === "table" && tab.unsaved) {
      setClosing(tab);
      return;
    }
    tabs.close(connectionId, id);
  }

  return (
    <div className={`flex min-h-0 flex-1 flex-col ${hidden ? "hidden" : ""}`}>
      <div data-tauri-drag-region="deep" className="hairline flex h-12 shrink-0 border-b">
        <TabStrip
          state={state}
          onActivate={(id) => tabs.activate(connectionId, id)}
          onClose={close}
          onOpen={() => tabs.open(connectionId)}
        />
      </div>
      {state.tabs.map((tab) =>
        tab.kind === "sql" ? (
          <QueryTabPane
            key={tab.id}
            connectionId={connectionId}
            tabId={tab.id}
            sql={tab.sql}
            hidden={hidden || tab.id !== state.activeId}
            onSqlChange={(sql) => tabs.writeSql(connectionId, tab.id, sql)}
            onRun={() => tabs.adopt(connectionId, tab.id)}
            onOpenStructure={(schema, table) =>
              tabs.openTable(connectionId, schema, table, { shows: "structure" })
            }
            onFindTable={onFindTable}
          />
        ) : tab.kind === "routine" ? (
          <RoutinePane
            key={tab.id}
            connectionId={connectionId}
            tab={tab}
            hidden={hidden || tab.id !== state.activeId}
            // Named apart from the definition's own tab, which stays read-only.
            onEdit={(sql) => tabs.open(connectionId, sql, `Edit ${tab.title}`)}
          />
        ) : tab.kind === "diagram" ? (
          <SchemaDiagramPane
            key={tab.id}
            connectionId={connectionId}
            schema={tab.schema}
            hidden={hidden || tab.id !== state.activeId}
            onOpenTable={(schema, table) => tabs.openTable(connectionId, schema, table)}
          />
        ) : tab.kind === "shown" ? (
          <ShownRowsPane
            key={tab.id}
            shown={tab.shown}
            hidden={hidden || tab.id !== state.activeId}
            onOpenQuery={() => tabs.open(connectionId, tab.shown.sql, tab.shown.title ?? undefined)}
          />
        ) : (
          <TablePreviewPane
            key={tab.id}
            connectionId={connectionId}
            tab={tab}
            hidden={hidden || tab.id !== state.activeId}
            onView={(view) => tabs.readTable(connectionId, tab.id, view)}
            onOpenRows={(schema, table, filter) =>
              tabs.openTable(connectionId, schema, table, { filter })
            }
            onUnsaved={(unsaved) => tabs.markUnsaved(connectionId, tab.id, unsaved)}
          />
        ),
      )}
      {closing && (
        <DiscardChangesDialog
          title={closing.title}
          onDiscard={() => {
            tabs.close(connectionId, closing.id);
            setClosing(null);
          }}
          onClose={() => setClosing(null)}
        />
      )}
    </div>
  );
}
