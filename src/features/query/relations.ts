/** Rows of a table that a foreign key joins to the row in hand. */
export type Related = { label: string; open: () => void };

/**
 * What a grid needs to lead from its rows to those joined to them. A row is
 * handed over as the grid shows it, unsaved edits included.
 */
export type GridRelations = {
  /** The column each foreign key column names, as `schema.table.column`. */
  references: ReadonlyMap<string, string>;
  /** The rows that the row's cell in `column` names. */
  referenced: (row: readonly unknown[], column: string) => Related[];
  /** The rows that name the row. */
  referencing: (row: readonly unknown[]) => Related[];
};
