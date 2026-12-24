import { useRef } from "react";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import { Modal } from "../../components/Modal";

type Props = {
  connection: ConnectionRecord;
  pending: boolean;
  onConfirm: () => void;
  onClose: () => void;
};

export function DeleteConnectionDialog({ connection, pending, onConfirm, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);

  return (
    <Modal dialog={dialog} busy={pending} onClose={onClose}>
      <h3 className="text-lg font-semibold">Delete {connection.label}?</h3>
      <p className="py-4">Its password is removed from the keychain as well.</p>
      <div className="modal-action">
        <button type="button" className="btn btn-sm btn-ghost" disabled={pending} onClick={onClose}>
          Cancel
        </button>
        <button
          type="button"
          className="btn btn-sm btn-error"
          disabled={pending}
          onClick={onConfirm}
        >
          {pending && <span className="loading loading-spinner loading-xs" />}
          Delete
        </button>
      </div>
    </Modal>
  );
}
