import { type FormEvent, useEffect, useId, useRef, useState } from "react";
import type { ConnectionRecord } from "../../bindings/ConnectionRecord";
import { useToast } from "../../components/useToast";
import { describeError } from "../../lib/invoke";
import { DRIVER_LABELS, type DriverKind } from "./driver";
import { DriverIcon } from "./DriverIcon";
import {
  EMPTY_FORM,
  type ConnectionFormValues,
  type FieldErrors,
  type FormMode,
  formValuesFrom,
  parseConnectionForm,
} from "./form";
import { useSaveConnection } from "./hooks";

/**
 * Every zone the webview can show a point in but `UTC`, which is the blank
 * choice, since it is what a connection shows unless told. Chromium leaves it
 * out of the list and WebKit may not.
 */
const TIME_ZONES = Intl.supportedValuesOf("timeZone").filter((zone) => zone !== "UTC");

const TITLES: Record<FormMode, string> = {
  new: "New connection",
  edit: "Edit connection",
  duplicate: "Duplicate connection",
};

type Props = {
  mode: FormMode;
  source: ConnectionRecord | null;
  onClose: () => void;
};

export function ConnectionFormDialog({ mode, source, onClose }: Props) {
  const { show } = useToast();
  const save = useSaveConnection();
  const dialog = useRef<HTMLDialogElement>(null);
  const fieldId = useId();
  const [values, setValues] = useState<ConnectionFormValues>(
    source ? formValuesFrom(source, mode) : EMPTY_FORM,
  );
  const [errors, setErrors] = useState<FieldErrors>({});

  // showModal is what puts the dialog in the top layer, giving it the focus
  // trap, the backdrop and Escape-to-close that an open attribute alone lacks.
  useEffect(() => {
    dialog.current?.showModal();
  }, []);

  function update<F extends keyof ConnectionFormValues>(field: F, value: ConnectionFormValues[F]) {
    setValues((current) => ({ ...current, [field]: value }));
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    const parsed = parseConnectionForm(values, mode, source);
    if (!parsed.ok) {
      setErrors(parsed.errors);
      return;
    }
    setErrors({});
    save.mutate(parsed.input, {
      onSuccess: () => {
        show(`Saved ${parsed.input.label}`, "success");
        onClose();
      },
      onError: (error) => show(describeError(error), "error"),
    });
  }

  return (
    <dialog
      ref={dialog}
      className="modal backdrop-blur-sm"
      onClose={onClose}
      // Escape and the backdrop would unmount the dialog mid-save, and the
      // mutation's callbacks go with it — no toast, no refreshed list.
      onCancel={(event) => {
        if (save.isPending) event.preventDefault();
      }}
    >
      {/* Wider than a modal's own width: a command is a line of shell, and
          reading one wrapped across a narrow box is reading it twice. */}
      <div className="modal-box w-11/12 max-w-2xl">
        <form onSubmit={handleSubmit}>
          <fieldset className="fieldset">
            <legend className="fieldset-legend text-lg">{TITLES[mode]}</legend>

            <Field id={`${fieldId}-label`} label="Label" error={errors.label}>
              <input
                id={`${fieldId}-label`}
                className={inputClass(errors.label)}
                value={values.label}
                onChange={(event) => update("label", event.target.value)}
              />
            </Field>

            <Field id={`${fieldId}-kind`} label="Driver">
              {/* An option can hold only text in WebKit, so the mark sits
                  beside the select and follows what it has chosen. A div
                  rather than daisyUI's label, which would name the select
                  a second time. */}
              <div className="select select-sm w-full">
                {/* daisyUI pulls the select a field's padding to its left, over
                    whatever sits beside it, so the mark keeps that much clear. */}
                <DriverIcon kind={values.kind} className="me-3 size-5" />
                <select
                  id={`${fieldId}-kind`}
                  value={values.kind}
                  onChange={(event) => update("kind", event.target.value as DriverKind)}
                >
                  {Object.entries(DRIVER_LABELS).map(([kind, label]) => (
                    <option key={kind} value={kind}>
                      {label}
                    </option>
                  ))}
                </select>
              </div>
            </Field>

            {values.kind === "postgres" ? (
              <>
                <div className="flex gap-3">
                  <div className="grow">
                    <Field id={`${fieldId}-host`} label="Host" error={errors.host}>
                      <input
                        id={`${fieldId}-host`}
                        className={inputClass(errors.host)}
                        value={values.host}
                        onChange={(event) => update("host", event.target.value)}
                      />
                    </Field>
                  </div>
                  <div className="w-28">
                    <Field id={`${fieldId}-port`} label="Port" error={errors.port}>
                      <input
                        id={`${fieldId}-port`}
                        className={inputClass(errors.port)}
                        inputMode="numeric"
                        value={values.port}
                        onChange={(event) => update("port", event.target.value)}
                      />
                    </Field>
                  </div>
                </div>

                <Field id={`${fieldId}-database`} label="Database" error={errors.database}>
                  <input
                    id={`${fieldId}-database`}
                    className={inputClass(errors.database)}
                    value={values.database}
                    onChange={(event) => update("database", event.target.value)}
                  />
                </Field>

                <Field id={`${fieldId}-username`} label="Username" error={errors.username}>
                  <input
                    id={`${fieldId}-username`}
                    className={inputClass(errors.username)}
                    value={values.username}
                    onChange={(event) => update("username", event.target.value)}
                  />
                </Field>

                <Field
                  id={`${fieldId}-secret`}
                  label="Password"
                  error={errors.secret}
                  // A BigQuery connection stores none, so making one PostgreSQL
                  // asks for it.
                  hint={
                    mode === "edit" && source?.config.kind === "postgres"
                      ? "Leave blank to keep the stored password."
                      : undefined
                  }
                >
                  <input
                    id={`${fieldId}-secret`}
                    className={inputClass(errors.secret)}
                    type="password"
                    value={values.secret}
                    onChange={(event) => update("secret", event.target.value)}
                  />
                </Field>
              </>
            ) : (
              <>
                <Field id={`${fieldId}-project`} label="Project" error={errors.project}>
                  <input
                    id={`${fieldId}-project`}
                    className={inputClass(errors.project)}
                    value={values.project}
                    onChange={(event) => update("project", event.target.value)}
                  />
                </Field>

                <Field
                  id={`${fieldId}-location`}
                  label="Location"
                  error={errors.location}
                  hint="Where the jobs run and where the catalog is read: US, EU, asia-northeast1."
                >
                  <input
                    id={`${fieldId}-location`}
                    className={inputClass(errors.location)}
                    value={values.location}
                    onChange={(event) => update("location", event.target.value)}
                  />
                </Field>

                <Field
                  id={`${fieldId}-credentials`}
                  label="Sign in with"
                  hint={
                    values.credentials === "gcloud"
                      ? "The account bq and gcloud use: gcloud auth login."
                      : "Application Default Credentials: gcloud auth application-default login."
                  }
                >
                  <select
                    id={`${fieldId}-credentials`}
                    className="select select-sm w-full"
                    value={values.credentials}
                    onChange={(event) =>
                      update(
                        "credentials",
                        event.target.value as ConnectionFormValues["credentials"],
                      )
                    }
                  >
                    <option value="gcloud">gcloud account</option>
                    <option value="adc">Application Default Credentials</option>
                  </select>
                </Field>

                {values.credentials === "gcloud" && (
                  <Field
                    id={`${fieldId}-account`}
                    label="Account"
                    hint="One gcloud auth list shows. Leave blank for gcloud's active account."
                  >
                    <input
                      id={`${fieldId}-account`}
                      className={inputClass()}
                      spellCheck={false}
                      placeholder="you@example.com"
                      value={values.account}
                      onChange={(event) => update("account", event.target.value)}
                    />
                  </Field>
                )}
              </>
            )}

            <Field
              id={`${fieldId}-command`}
              label="Command"
              error={errors.command}
              hint="Run before connecting, from the connection's header: a port forward or an SSH tunnel. Unless the connection is production, an agent that needs it starts it too. Optional."
            >
              <input
                id={`${fieldId}-command`}
                className={`${inputClass(errors.command)} font-mono`}
                spellCheck={false}
                placeholder="ssh -N -L 5432:db.internal:5432 bastion"
                value={values.command}
                onChange={(event) => update("command", event.target.value)}
              />
            </Field>
            <label className="label mt-1 cursor-pointer">
              <input
                type="checkbox"
                className="checkbox checkbox-sm"
                // Kept while the command is blank, so clearing it to retype loses nothing.
                disabled={values.command.trim() === ""}
                checked={values.commandWhileSelected}
                onChange={(event) => update("commandWhileSelected", event.target.checked)}
              />
              Run it only while this connection is selected
            </label>

            <Field
              id={`${fieldId}-time-zone`}
              label="Time zone"
              hint="Points in time, such as timestamptz, are shown in this zone. The value is the same whichever zone reads it."
            >
              <select
                id={`${fieldId}-time-zone`}
                className="select select-sm w-full"
                value={values.timeZone}
                onChange={(event) => update("timeZone", event.target.value)}
              >
                <option value="">UTC</option>
                {/* One stored under a name this webview no longer lists stays
                    chosen rather than falling back to UTC unseen. */}
                {values.timeZone !== "" && !TIME_ZONES.includes(values.timeZone) && (
                  <option value={values.timeZone}>{values.timeZone}</option>
                )}
                {TIME_ZONES.map((zone) => (
                  <option key={zone} value={zone}>
                    {zone}
                  </option>
                ))}
              </select>
            </Field>

            <label className="label mt-1 cursor-pointer">
              <input
                type="checkbox"
                className="checkbox checkbox-sm checkbox-error"
                checked={values.production}
                onChange={(event) => update("production", event.target.checked)}
              />
              Production: every statement that writes asks first
            </label>

            <label className="label mt-1 cursor-pointer">
              <input
                type="checkbox"
                className="checkbox checkbox-sm"
                checked={values.openToAgents}
                onChange={(event) => update("openToAgents", event.target.checked)}
              />
              Open to agents: they can list it and read what it holds
            </label>

            {values.kind === "bigquery" && (
              <Field
                id={`${fieldId}-scan-limit`}
                label="Agents' daily scan limit (GiB)"
                error={errors.agentScanLimit}
                hint="A query that would pass it is refused before it runs. Leave blank for no limit."
              >
                <input
                  id={`${fieldId}-scan-limit`}
                  className={inputClass(errors.agentScanLimit)}
                  inputMode="decimal"
                  value={values.agentScanLimit}
                  onChange={(event) => update("agentScanLimit", event.target.value)}
                />
              </Field>
            )}
          </fieldset>

          <div className="modal-action">
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={save.isPending}
              onClick={onClose}
            >
              Cancel
            </button>
            <button type="submit" className="btn btn-sm btn-primary" disabled={save.isPending}>
              {save.isPending && <span className="loading loading-spinner loading-xs" />}
              Save
            </button>
          </div>
        </form>
      </div>
      <form method="dialog" className="modal-backdrop">
        <button type="submit" disabled={save.isPending}>
          Close
        </button>
      </form>
    </dialog>
  );
}

function inputClass(error?: string) {
  return error ? "input input-sm input-error w-full" : "input input-sm w-full";
}

function Field({
  id,
  label,
  error,
  hint,
  children,
}: {
  id: string;
  label: string;
  error?: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <>
      <label className="label" htmlFor={id}>
        {label}
      </label>
      {children}
      {error ? (
        <p className="validator-hint text-error visible mt-0">{error}</p>
      ) : (
        hint && <p className="label mt-0">{hint}</p>
      )}
    </>
  );
}
