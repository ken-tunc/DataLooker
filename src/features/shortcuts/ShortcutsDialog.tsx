import { useId, useRef } from "react";
import { Keys } from "../../components/Keys";
import { Modal } from "../../components/Modal";
import { SHORTCUT_GROUPS } from "./shortcuts";

export function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();

  return (
    <Modal dialog={dialog} labelledBy={heading} className="max-w-2xl" onClose={onClose}>
      <h3 id={heading} className="text-lg font-semibold">
        Keyboard shortcuts
      </h3>
      <div className="mt-4 grid grid-cols-2 gap-x-8 gap-y-5">
        {SHORTCUT_GROUPS.map((group) => (
          <section key={group.title} aria-label={group.title}>
            <h4 className="section-title mb-1">{group.title}</h4>
            <dl className="grid grid-cols-[auto_1fr] items-baseline gap-x-3 gap-y-1.5 text-sm">
              {group.shortcuts.map((shortcut) => (
                <div key={shortcut.what} className="contents">
                  <dt className="flex gap-1 whitespace-nowrap">
                    {shortcut.keys.map((keys) => (
                      <Keys key={keys} keys={keys} size="sm" />
                    ))}
                  </dt>
                  <dd>{shortcut.what}</dd>
                </div>
              ))}
            </dl>
          </section>
        ))}
      </div>
      <div className="modal-action">
        <button
          type="button"
          className="btn btn-sm btn-ghost"
          onClick={() => dialog.current?.close()}
        >
          Close
        </button>
      </div>
    </Modal>
  );
}
