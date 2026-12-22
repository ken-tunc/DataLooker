import type { Size } from "../../lib/panZoom";

/**
 * What a class can have given an element, and a file has no stylesheet to say.
 * Each is inherited, so it is written only where it changes.
 */
const STYLES = [
  "fill",
  "stroke",
  "stroke-width",
  "font-family",
  "font-size",
  "font-weight",
  "font-style",
  "text-anchor",
] as const;

const MARGIN = 24;

/**
 * The drawing as a file that stands alone: at its own size whatever the
 * reader's zoom, on the page's background, each class written out as what it
 * came to. It has to be on screen, which is where classes come to anything.
 */
export function toSvg(drawing: SVGGElement, { width, height }: Size): string {
  const copy = drawing.cloneNode(true) as SVGGElement;
  const originals = [drawing, ...drawing.querySelectorAll("*")];
  const read = colourReader();
  [copy, ...copy.querySelectorAll("*")].forEach((element, index) => {
    const original = originals[index]!;
    const style = getComputedStyle(original);
    const around = index === 0 ? null : getComputedStyle(original.parentElement!);
    for (const name of STYLES) {
      const value = style.getPropertyValue(name);
      // One the drawing set itself may only repeat what is around it.
      element.removeAttribute(name);
      if (value === around?.getPropertyValue(name)) continue;
      if (name !== "fill" && name !== "stroke") {
        element.setAttribute(name, value);
        continue;
      }
      const { colour, opacity } = read(value);
      element.setAttribute(name, colour);
      // Inherited too, so an opaque colour inside a faint one has to say so.
      element.setAttribute(`${name}-opacity`, opacity);
    }
    for (const name of ["class", "role", "tabindex", "aria-label"]) element.removeAttribute(name);
  });
  copy.setAttribute("transform", `translate(${MARGIN} ${MARGIN})`);

  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const [across, down] = [Math.ceil(width + MARGIN * 2), Math.ceil(height + MARGIN * 2)];
  svg.setAttribute("width", String(across));
  svg.setAttribute("height", String(down));
  svg.setAttribute("viewBox", `0 0 ${across} ${down}`);
  const page = document.createElementNS("http://www.w3.org/2000/svg", "rect");
  page.setAttribute("width", "100%");
  page.setAttribute("height", "100%");
  page.setAttribute(
    "fill",
    read(getComputedStyle(document.documentElement).getPropertyValue("--color-base-100")).colour,
  );
  svg.append(page, copy);
  return new XMLSerializer().serializeToString(svg);
}

type Painted = { colour: string; opacity: string };

/**
 * The theme's colours are `oklch()` and `color-mix()`, which a browser reads
 * and most other things that open an SVG do not. A canvas paints any of them
 * and says what it painted. The opacity is kept apart, since `rgba()` is not
 * read everywhere either.
 */
function colourReader(): (colour: string) => Painted {
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  const known = new Map<string, Painted>([["none", { colour: "none", opacity: "1" }]]);
  return (colour) => {
    const read = known.get(colour);
    if (read || !context) return read ?? { colour, opacity: "1" };
    context.clearRect(0, 0, 1, 1);
    context.fillStyle = colour;
    context.fillRect(0, 0, 1, 1);
    const [red, green, blue, alpha] = context.getImageData(0, 0, 1, 1).data;
    const written = {
      colour: `rgb(${red}, ${green}, ${blue})`,
      opacity: String(Math.round((alpha! / 255) * 100) / 100),
    };
    known.set(colour, written);
    return written;
  };
}
