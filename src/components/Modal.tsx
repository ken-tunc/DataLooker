import { type ReactNode, type RefObject, useEffect } from "react";

type Props = {
  /**
   * Held by the caller, whose buttons close the dialog through it rather than
   * by unmounting it: a native close is what hands the focus back to whatever
   * held it before.
   */
  dialog: RefObject<HTMLDialogElement | null>;
  /** Names the dialog, where nothing in it is its title. */
  label?: string;
  /** The id of the title that names the dialog. */
  labelledBy?: string;
  /** Neither Escape nor the backdrop closes the dialog while this holds. */
  busy?: boolean;
  /** Hangs from the top of the window, so that a list may grow under its field. */
  top?: boolean;
  /** Sizes and lays out the box. */
  className?: string;
  onClose: () => void;
  children: ReactNode;
};

export function Modal({
  dialog,
  label,
  labelledBy,
  busy = false,
  top = false,
  className = "",
  onClose,
  children,
}: Props) {
  // `showModal` is what puts the dialog in the top layer, giving it the focus
  // trap, the backdrop and Escape-to-close that an open attribute alone lacks.
  useEffect(() => {
    dialog.current?.showModal();
  }, [dialog]);

  return (
    <dialog
      ref={dialog}
      className={`modal backdrop-blur-sm ${top ? "items-start" : ""}`}
      aria-label={label}
      aria-labelledby={labelledBy}
      onClose={onClose}
      // Closing unmounts the dialog, and the callbacks of a mutation still
      // running go with it: no toast, no refreshed list.
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      <div className={`modal-box ${className}`}>{children}</div>
      <form method="dialog" className="modal-backdrop">
        {/* The backdrop is there to be clicked. Tabbing to it would move the
            keyboard onto a button nothing is drawn for. */}
        <button type="submit" tabIndex={-1} disabled={busy}>
          Close
        </button>
      </form>
    </dialog>
  );
}
