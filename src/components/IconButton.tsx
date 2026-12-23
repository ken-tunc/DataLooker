import type { LucideIcon } from "lucide-react";
import type { ComponentProps } from "react";

const SIZES = {
  xs: { button: "btn-xs", icon: "size-3.5" },
  sm: { button: "btn-sm", icon: "size-4" },
} as const;

type Props = Omit<ComponentProps<"button">, "aria-label" | "children"> & {
  icon: LucideIcon;
  /** Required, since the icon says nothing to a screen reader. Also the tooltip, unless `title` says more. */
  label: string;
  size?: keyof typeof SIZES;
  /** Shows a spinner in the icon's place. It does not disable the button. */
  busy?: boolean;
};

export function IconButton({
  icon: Icon,
  label,
  size = "sm",
  busy = false,
  title = label,
  type = "button",
  className = "",
  ...rest
}: Props) {
  return (
    <button
      {...rest}
      type={type}
      // daisyUI takes a disabled button out of the pointer's reach, and its
      // tooltip with it, which is all that says what the icon does.
      className={`btn btn-square shrink-0 disabled:pointer-events-auto disabled:cursor-default ${SIZES[size].button} ${className}`}
      aria-label={label}
      title={title}
    >
      {busy ? (
        <span className="loading loading-spinner loading-xs" aria-hidden />
      ) : (
        <Icon className={SIZES[size].icon} aria-hidden />
      )}
    </button>
  );
}
