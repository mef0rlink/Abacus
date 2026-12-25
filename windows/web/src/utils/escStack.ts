import { useEffect, useRef } from "preact/hooks";

interface EscapeEntry {
  id: number;
  handler: () => void;
}

let nextId = 1;
const stack: EscapeEntry[] = [];
let listenerAttached = false;

function handleGlobalKeyDown(e: KeyboardEvent): void {
  if (e.key !== "Escape") return;
  const top = stack[stack.length - 1];
  if (!top) return;
  e.preventDefault();
  e.stopPropagation();
  top.handler();
}

function ensureListener(): void {
  if (!listenerAttached && typeof window !== "undefined") {
    window.addEventListener("keydown", handleGlobalKeyDown);
    listenerAttached = true;
  }
}

function cleanupListener(): void {
  if (listenerAttached && stack.length === 0 && typeof window !== "undefined") {
    window.removeEventListener("keydown", handleGlobalKeyDown);
    listenerAttached = false;
  }
}

/**
 * Registers a LIFO Escape layer so pressing Escape once only dismisses the topmost modal/draft (W20).
 * Passing a no-op handler while `submitting` prevents closing the dialog AND stops Escape from falling through.
 */
export function pushEscapeLayer(handler: () => void): () => void {
  ensureListener();
  const entry: EscapeEntry = { id: nextId++, handler };
  stack.push(entry);
  return () => {
    const idx = stack.findIndex((item) => item.id === entry.id);
    if (idx !== -1) {
      stack.splice(idx, 1);
    }
    cleanupListener();
  };
}

/** Exposed for unit tests inspecting active layer depth. */
export function escapeLayerCount(): number {
  return stack.length;
}

/** Exposed for unit tests simulating an Escape press through the same dispatch path. */
export function dispatchTopEscape(): boolean {
  const top = stack[stack.length - 1];
  if (!top) return false;
  top.handler();
  return true;
}

/** React/Preact hook binding a component's Escape behavior to the global LIFO stack. */
export function useEscapeLayer(active: boolean, onEscape: () => void): void {
  const handlerRef = useRef(onEscape);
  handlerRef.current = onEscape;

  useEffect(() => {
    if (!active) return;
    return pushEscapeLayer(() => {
      handlerRef.current();
    });
  }, [active]);
}
