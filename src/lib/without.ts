/** `record` without `key`. A function, since the React Compiler reads no computed key in a pattern. */
export function without<T>(record: Record<PropertyKey, T>, key: PropertyKey): Record<string, T> {
  const { [key]: _left, ...rest } = record;
  return rest;
}
