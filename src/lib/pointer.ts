/**
 * Whether the reader moved the pointer. The browser also reports a pointer at
 * rest when what is under it changes, as it does in a list narrowed by typing:
 * Chromium with `mouseenter`, WebKit with a `mousemove` of no distance too. A
 * list that followed those would take the selection from the keyboard.
 */
export function pointerMoved(event: { movementX: number; movementY: number }) {
  return event.movementX !== 0 || event.movementY !== 0;
}
