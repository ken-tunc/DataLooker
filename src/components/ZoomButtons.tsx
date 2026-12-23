import { Maximize, ZoomIn, ZoomOut } from "lucide-react";
import { IconButton } from "./IconButton";

type Props = {
  onZoom: (factor: number) => void;
  onFit: () => void;
  /** What the last button says it does, such as `Fit the plan`. */
  fitLabel: string;
};

/** Over a canvas's corner; what is around it has to be `relative`. */
export function ZoomButtons({ onZoom, onFit, fitLabel }: Props) {
  return (
    <div className="absolute top-2 right-2 join">
      <IconButton
        icon={ZoomIn}
        label="Zoom in"
        size="xs"
        className="join-item"
        onClick={() => onZoom(1.25)}
      />
      <IconButton
        icon={ZoomOut}
        label="Zoom out"
        size="xs"
        className="join-item"
        onClick={() => onZoom(0.8)}
      />
      <IconButton
        icon={Maximize}
        label={fitLabel}
        size="xs"
        className="join-item"
        onClick={onFit}
      />
    </div>
  );
}
