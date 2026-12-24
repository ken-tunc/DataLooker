import { useId, useRef } from "react";
import { Modal } from "../../components/Modal";

type Props = {
  title: string;
  onDiscard: () => void;
  onClose: () => void;
};

export function DiscardChangesDialog({ title, onDiscard, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();

  return (
    <Modal dialog={dialog} labelledBy={heading} onClose={onClose}>
      <h3 id={heading} className="text-lg font-semibold">
        Close {title}?
      </h3>
      <p className="py-4">Its unsaved changes are discarded.</p>
      <div className="modal-action">
        <button
          type="button"
          className="btn btn-sm btn-ghost"
          onClick={() => dialog.current?.close()}
        >
          Keep editing
        </button>
        <button
          type="button"
          className="btn btn-sm btn-warning"
          onClick={() => {
            onDiscard();
            dialog.current?.close();
          }}
        >
          Discard changes
        </button>
      </div>
    </Modal>
  );
}
