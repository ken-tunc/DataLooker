import { type KeyboardEvent, useId, useState } from "react";
import { ZoomButtons } from "../../components/ZoomButtons";
import { reveal, usePanZoom } from "../../lib/panZoom";
import { decimal, HEAVY, integer, percent, shareOf } from "./format";
import { BOX, fit, layout, type Spot } from "./layout";
import type { PlanNode } from "./plan";

type Props = {
  root: PlanNode;
  /** In the depth-first order the table lists them in, which is the order the keys walk. */
  nodes: PlanNode[];
  /** What a node's own time is a share of. */
  whole: number;
  selected: number | null;
  onSelect: (index: number) => void;
  onKeyDown: (event: KeyboardEvent<HTMLElement>) => void;
  /** Put on the element that takes the focus. */
  surface: string;
};

/** How wide the line carrying the most rows is; the rest shrink by the root of their share. */
const WIDEST = 6;

export function PlanGraph({ root, nodes, whole, selected, onSelect, onKeyDown, surface }: Props) {
  const graph = layout(root);
  const nodeId = useId();
  const { setViewport, measured, view, setMoved, drag, zoomBy } = usePanZoom(graph, fit);

  // The keys move the selection, not the view, so a node picked off screen is
  // brought on, and kept on when the viewport narrows, as it does when the
  // details pane opens with a selection. Nothing else moves the view: not the
  // reader's own pans, and not a fit to the narrower viewport, so the view is
  // held as it is the moment a node is picked.
  const [seen, setSeen] = useState({ selected, measured });
  const spot = selected === null ? undefined : graph.spots[selected];
  const box = spot && { x: spot.x, y: spot.y, width: BOX.width, height: BOX.height };
  if (selected !== seen.selected || measured !== seen.measured) {
    setSeen({ selected, measured });
    if (view && measured && selected !== seen.selected) {
      setMoved(box ? reveal(view, box, measured) : view);
    } else if (view && measured && box) {
      setMoved(reveal(view, box, measured));
    }
  }

  const busiest = Math.max(1, ...graph.edges.map(({ rows }) => rows));
  const centre = (index: number) => graph.spots[index]!.x + BOX.width / 2;

  return (
    <div
      ref={setViewport}
      id={surface}
      role="tree"
      aria-label="Plan graph"
      aria-activedescendant={selected === null ? undefined : `${nodeId}-${selected}`}
      tabIndex={0}
      className="focus-visible:outline-primary relative min-h-0 min-w-0 flex-1 overflow-hidden outline-none focus-visible:outline-2 focus-visible:-outline-offset-2"
      onKeyDown={onKeyDown}
    >
      {view && (
        <svg className="block h-full w-full select-none">
          <rect
            width="100%"
            height="100%"
            className="cursor-grab fill-transparent active:cursor-grabbing"
            onPointerDown={drag}
          />
          <g transform={`translate(${view.x} ${view.y}) scale(${view.k})`}>
            {graph.edges.map(({ from, to, rows }) => {
              const below = graph.spots[from]!;
              const above = graph.spots[to]!;
              const middle = (below.y + above.y + BOX.height) / 2;
              return (
                <path
                  key={`${from}-${to}`}
                  d={`M ${centre(from)} ${below.y} C ${centre(from)} ${middle}, ${centre(to)} ${middle}, ${centre(to)} ${above.y + BOX.height}`}
                  className="stroke-base-content/35 fill-none"
                  strokeWidth={1 + (WIDEST - 1) * Math.sqrt(rows / busiest)}
                >
                  <title>{`${integer.format(rows)} rows`}</title>
                </path>
              );
            })}
            {graph.ctes.map(({ from, to }) => {
              const body = graph.spots[from]!;
              const scan = graph.spots[to]!;
              return (
                <path
                  key={`cte-${from}-${to}`}
                  d={`M ${centre(from)} ${body.y} L ${centre(to)} ${scan.y + BOX.height}`}
                  className="stroke-base-content/35 fill-none"
                  strokeDasharray="4 4"
                  data-cte=""
                >
                  <title>What the CTE made, read by this scan</title>
                </path>
              );
            })}
            {nodes.map((node, index) => (
              <Node
                // The list is fixed for as long as this plan is shown.
                // oxlint-disable-next-line no-array-index-key
                key={index}
                id={`${nodeId}-${index}`}
                node={node}
                spot={graph.spots[index]!}
                whole={whole}
                selected={index === selected}
                onSelect={() => onSelect(index)}
              />
            ))}
          </g>
        </svg>
      )}
      <ZoomButtons onZoom={zoomBy} onFit={() => setMoved(null)} fitLabel="Fit the plan" />
    </div>
  );
}

/** Cut to what a box holds, since SVG text does not wrap or clip itself. */
function clip(text: string, fits: number) {
  return text.length > fits ? `${text.slice(0, fits - 1)}…` : text;
}

function Node({
  id,
  node,
  spot,
  whole,
  selected,
  onSelect,
}: {
  id: string;
  node: PlanNode;
  spot: Spot;
  whole: number;
  selected: boolean;
  onSelect: () => void;
}) {
  const actual = node.actual;
  const never = actual !== null && actual.loops === 0;
  const share = shareOf(actual?.selfMs, whole);
  const heavy = !never && share >= HEAVY;
  const flagged = node.warnings.length + (node.misestimate ? 1 : 0);
  const reads = [node.target, node.role].filter(Boolean).join(" · ");
  const measured = actual
    ? never
      ? "never executed"
      : // Rows per loop are an average, so their total is whole only once rounded.
        `${integer.format(actual.rows * actual.loops)} rows · ${percent(share)}`
    : `~${decimal.format(node.estimatedRows)} rows · cost ${integer.format(node.cost)}`;

  return (
    <g
      id={id}
      role="treeitem"
      aria-level={spot.depth + 1}
      aria-selected={selected}
      aria-label={[node.operation, reads, measured].filter(Boolean).join(", ")}
      transform={`translate(${spot.x} ${spot.y})`}
      className={`cursor-default ${never ? "opacity-50" : ""}`}
      onClick={onSelect}
    >
      <rect
        width={BOX.width}
        height={BOX.height}
        rx={8}
        strokeWidth={selected ? 2 : 1}
        className={`${heavy ? "fill-warning/15" : "fill-base-200"} ${
          selected ? "stroke-primary" : heavy ? "stroke-warning" : "stroke-base-content/25"
        }`}
      />
      <text x={12} y={20} className="fill-base-content text-[13px] font-medium">
        {clip(node.operation, flagged ? 21 : 25)}
      </text>
      {flagged > 0 && (
        <text x={BOX.width - 12} y={20} textAnchor="end" className="fill-warning text-[11px]">
          {`⚠ ${flagged}`}
        </text>
      )}
      <text x={12} y={38} className="fill-faint font-mono text-[11px]">
        {clip(reads, 28)}
      </text>
      <text x={12} y={56} className="fill-muted text-[11px] tabular-nums">
        {measured}
      </text>
    </g>
  );
}
