import { Maximize, ZoomIn, ZoomOut } from "lucide-react";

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
      <button
        type="button"
        className="btn btn-xs btn-square join-item"
        aria-label="Zoom in"
        onClick={() => onZoom(1.25)}
      >
        <ZoomIn size={14} />
      </button>
      <button
        type="button"
        className="btn btn-xs btn-square join-item"
        aria-label="Zoom out"
        onClick={() => onZoom(0.8)}
      >
        <ZoomOut size={14} />
      </button>
      <button
        type="button"
        className="btn btn-xs btn-square join-item"
        aria-label={fitLabel}
        onClick={onFit}
      >
        <Maximize size={14} />
      </button>
    </div>
  );
}
