import { type KeyboardEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { stepFor } from "../lib/keys";
import { pointerMoved } from "../lib/pointer";

type Colorizer = (line: string) => string;

let loading: Promise<Colorizer> | null = null;

/**
 * The editor's own tokenizer, as `SqlText` uses, but synchronous: colouring a
 * keystroke asynchronously would paint the new text a frame before its colours.
 * One model is enough, since a line is coloured the moment it is set.
 */
function loadColorizer(): Promise<Colorizer> {
  loading ??= (async () => {
    const { editor, SQL_LANGUAGE } = await import("../features/sql-editor/monaco");
    // Settles once the language's tokenizer has loaded; before that a model
    // tokenizes everything as plain text.
    await editor.colorize("", SQL_LANGUAGE, {});
    const model = editor.createModel("", SQL_LANGUAGE);
    return (line: string) => {
      model.setValue(line);
      return editor.colorizeModelLine(model, 1);
    };
  })();
  return loading;
}

/** A word that could go where the caret is. */
export type Suggestion = {
  /** What the list shows and the typed word is matched against. */
  label: string;
  /** What is written in its place: a name may need quoting. */
  insert: string;
  detail?: string;
};

/** The options, and where the word they would replace starts; it ends at the caret. */
export type Suggestions = {
  start: number;
  options: Suggestion[];
  /**
   * The word typed is already a word of its own, so Enter submits it unless
   * the reader has moved to an option.
   */
  whole?: boolean;
};

/** Text put in place of what is between `from` and `to`, and where the caret goes. */
export type Edit = { from: number; to: number; insert: string; cursor: number };

type Props = {
  /** The input's accessible name: the coloured copy is hidden from readers. */
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  className?: string;
  /**
   * What to offer as the reader types, or on ⌃Space (`explicit`). Without it
   * the input offers nothing.
   */
  suggest?: (text: string, cursor: number, explicit: boolean) => Suggestions | null;
  /** What a key does here instead of what it always does, or null for that. */
  edit?: (text: string, cursor: number, key: string) => Edit | null;
};

/**
 * A one-line input whose SQL is coloured: the input's own text is transparent
 * over a coloured copy, so the caret, selection and editing stay the browser's.
 * Suggestions open below it as a list the input keeps the keyboard for.
 */
export function SqlInput({ label, value, onChange, placeholder, className, suggest, edit }: Props) {
  const [colorize, setColorize] = useState<Colorizer | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const overlay = useRef<HTMLSpanElement>(null);
  const list = useRef<HTMLUListElement>(null);

  // Opened by typing or ⌃Space; whatever else moves the caret closes it.
  const [asked, setAsked] = useState<{ cursor: number; explicit: boolean } | null>(null);
  const [active, setActive] = useState(0);
  // Whether the reader has moved through the list since it opened.
  const [moved, setMoved] = useState(false);
  // Where the caret goes once an accepted word has reached the input.
  const caret = useRef<number | null>(null);
  const base = useId();
  const listId = `${base}-options`;
  const optionId = (index: number) => `${base}-option-${index}`;

  const suggestions = asked && suggest ? suggest(value, asked.cursor, asked.explicit) : null;
  const options = suggestions?.options ?? [];
  // The options can shrink under the selection as the reader types.
  const selected = Math.min(active, Math.max(options.length - 1, 0));

  useEffect(() => {
    let live = true;
    loadColorizer()
      .then((colorizer) => {
        if (live) setColorize(() => colorizer);
      })
      // The input's own text stays visible.
      .catch(() => {});
    return () => {
      live = false;
    };
  }, []);

  // The coloured copy has to scroll with the text the input scrolled to keep
  // the caret in view.
  function follow() {
    if (input.current && overlay.current) {
      overlay.current.style.translate = `${-input.current.scrollLeft}px 0`;
    }
  }
  useLayoutEffect(follow);

  useLayoutEffect(() => {
    const at = caret.current;
    if (at === null || !input.current || input.current.value !== value) return;
    caret.current = null;
    input.current.setSelectionRange(at, at);
    follow();
  });

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [selected, suggestions?.start]);

  function open(explicit: boolean) {
    setAsked({ cursor: input.current?.selectionStart ?? value.length, explicit });
    setActive(0);
    setMoved(false);
  }

  function accept(index: number) {
    const option = options[index];
    if (!suggestions || !option || !asked) return;
    const before = value.slice(0, suggestions.start) + option.insert;
    caret.current = before.length;
    setAsked(null);
    onChange(before + value.slice(asked.cursor));
  }

  /** Whether the key was one `edit` answers for. */
  function editByKey(event: KeyboardEvent<HTMLInputElement>): boolean {
    const field = event.currentTarget;
    const { selectionStart, selectionEnd } = field;
    // ⌘⌫ and ⌥⌫ take more than a character, and a selection is replaced whole.
    if (event.metaKey || event.ctrlKey || (event.altKey && event.key === "Backspace")) return false;
    if (selectionStart === null || selectionStart !== selectionEnd) return false;
    const change = edit?.(value, selectionStart, event.key);
    if (!change) return false;
    event.preventDefault();
    // Moving the caret alone closes the list only once the key is released, and
    // an Enter before that would accept a word. An edit asks again by itself.
    setAsked(null);
    if (change.from !== change.to || change.insert !== "") {
      field.setSelectionRange(change.from, change.to);
      // Deprecated, but the only edit from a script that ⌘Z can undo.
      document.execCommand(change.insert === "" ? "delete" : "insertText", false, change.insert);
    }
    field.setSelectionRange(change.cursor, change.cursor);
    return true;
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    // A key that composes a character belongs to the input method. WebKit marks
    // the key that starts or ends a composition only with the code 229.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.ctrlKey && event.key === " " && suggest) {
      event.preventDefault();
      open(true);
      return;
    }
    if (editByKey(event)) return;
    if (options.length === 0) return;
    const step = stepFor(event);
    if (step !== 0) {
      event.preventDefault();
      // Wraps around.
      setActive((options.length + selected + step) % options.length);
      setMoved(true);
    } else if (event.key === "Enter" && suggestions?.whole && !moved) {
      // Let the form submit the word as typed.
      setAsked(null);
    } else if (event.key === "Enter" || event.key === "Tab") {
      // Rather than submit the form, or leave the field.
      event.preventDefault();
      accept(selected);
    } else if (event.key === "Escape") {
      // Closing the list is all Escape does here.
      event.preventDefault();
      event.stopPropagation();
      setAsked(null);
    } else if (["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) {
      setAsked(null);
    }
  }

  const html = colorize?.(value) ?? null;
  const expanded = options.length > 0;

  return (
    <label className={`input relative font-mono ${className ?? ""}`}>
      <span className="relative flex h-full min-w-0 grow overflow-hidden">
        {html !== null && (
          <span
            ref={overlay}
            aria-hidden
            className="pointer-events-none absolute inset-y-0 left-0 flex items-center whitespace-pre"
            // Monaco escapes the text it colours.
            dangerouslySetInnerHTML={{ __html: html }}
          />
        )}
        <input
          ref={input}
          aria-label={label}
          role={suggest ? "combobox" : undefined}
          aria-autocomplete={suggest ? "list" : undefined}
          aria-expanded={suggest ? expanded : undefined}
          aria-controls={expanded ? listId : undefined}
          aria-activedescendant={expanded ? optionId(selected) : undefined}
          className={html === null ? "" : "caret-base-content text-transparent"}
          placeholder={placeholder}
          spellCheck={false}
          autoComplete="off"
          value={value}
          onChange={(event) => {
            onChange(event.target.value);
            open(false);
          }}
          onKeyDown={onKeyDown}
          onBlur={() => setAsked(null)}
          // A click moves the caret somewhere the list was not asked about.
          onMouseDown={() => setAsked(null)}
          onScroll={follow}
          onSelect={(event) => {
            follow();
            // Whatever moved the caret (⌃A, ⌘←, a selection), the list was
            // asked about where it was.
            const { selectionStart, selectionEnd } = event.currentTarget;
            setAsked((now) =>
              now && (selectionStart !== now.cursor || selectionEnd !== now.cursor) ? null : now,
            );
          }}
        />
      </span>
      {expanded && (
        <ul
          ref={list}
          id={listId}
          role="listbox"
          aria-label={`${label} suggestions`}
          className="menu menu-xs bg-base-200 rounded-box border-base-content/10 absolute top-full left-0 z-20 mt-1 max-h-60 min-w-56 flex-nowrap overflow-y-auto border shadow-lg"
        >
          {options.map((option, index) => (
            <li key={option.insert} role="presentation">
              <div
                id={optionId(index)}
                role="option"
                aria-selected={index === selected}
                className={`flex gap-4 ${index === selected ? "menu-active" : ""}`}
                // Keep the focus, and the caret, in the input.
                onMouseDown={(event) => event.preventDefault()}
                onMouseMove={(event) => {
                  if (!pointerMoved(event)) return;
                  setActive(index);
                  setMoved(true);
                }}
                onClick={() => accept(index)}
              >
                <span className="grow">{option.label}</span>
                {option.detail && <span className="text-muted">{option.detail}</span>}
              </div>
            </li>
          ))}
        </ul>
      )}
    </label>
  );
}
