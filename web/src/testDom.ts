// A page (happy-dom) for a test that uses the interface as a person does:
// click, pick, type, and see what's there after. react-dom/server renders a
// page once and can't. Import it before anything else: React looks for a page
// as it's loaded.
import { afterEach } from "node:test";
import { Window } from "happy-dom";

const page = new Window({ url: "http://localhost/" });
const g = globalThis as Record<string, unknown>;
g.IS_REACT_ACT_ENVIRONMENT = true;
g.window = page;
const elements = Object.getOwnPropertyNames(page).filter((k) => /^HTML\w*Element$/.test(k));
for (const k of [...elements, "document", "location", "history", "localStorage", "Node", "Element", "Event", "MutationObserver", "ResizeObserver", "IntersectionObserver", "getComputedStyle", "requestAnimationFrame", "cancelAnimationFrame"])
  Object.defineProperty(g, k, { value: (page as unknown as Record<string, unknown>)[k], configurable: true, writable: true });
// (happy-dom looks a field's datalist up by a selector React's ids aren't valid in; nothing here reads it.)
Object.defineProperty((page as unknown as { HTMLInputElement: { prototype: object } }).HTMLInputElement.prototype, "list", { get: () => null, configurable: true });

const { act } = await import("react");
const { createRoot } = await import("react-dom/client");

/** Do `fn` and let the page draw what comes of it. */
export function acted(fn: () => void): void {
  act(() => fn());
}

/** `ms` later, with what the page did meanwhile drawn. */
export const later = (ms: number) => act(() => new Promise<void>((r) => setTimeout(r, ms)));

/** What's drawn, to take away after a test however it ended: a page left up has timers, and the run would wait for them. */
const mounted = new Set<() => void>();
afterEach(() => mounted.forEach((unmount) => unmount()));

/** `node` drawn on the page: its element, and how to take it away before the test's end. */
export function mount(node: React.ReactNode): { at: HTMLElement; unmount: () => void } {
  const at = document.createElement("div");
  document.body.append(at);
  const root = createRoot(at);
  const unmount = () => {
    if (!mounted.delete(unmount)) return;
    acted(() => root.unmount());
    at.remove();
  };
  mounted.add(unmount);
  acted(() => root.render(node));
  return { at, unmount };
}

export const click = (el: Element) => acted(() => (el as HTMLElement).click());

/** Set a field's value as the browser does (React watches the element's own `value`), so its change is heard. */
function put(el: Element, value: string, event: string): void {
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!.call(el, value);
  el.dispatchEvent(new Event(event, { bubbles: true }));
}

/** Pick `value` in a menu. */
export const pick = (el: Element, value: string) => acted(() => put(el, value, "change"));

/** Type `text` over what a field has, and leave it. */
export function type(el: Element, text: string): void {
  const field = el as HTMLInputElement;
  acted(() => field.focus());
  acted(() => put(field, text, "input"));
  acted(() => field.blur());
}
