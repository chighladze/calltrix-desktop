type ErrorPhase = "render_error" | "runtime_error" | "unhandled_rejection" | "bootstrap_error";
export interface RuntimeDiagnosticInput {
  runtime: {
    phase: ErrorPhase;
    errorKind: "type_error" | "range_error" | "syntax_error" | "reference_error" | "uri_error" | "eval_error" | "aggregate_error" | "error" | "other";
    line: number | null;
    column: number | null;
  };
}
type Submit = (input: RuntimeDiagnosticInput) => unknown;

export function safeErrorKind(error: unknown): RuntimeDiagnosticInput["runtime"]["errorKind"] {
  try {
    if (error instanceof TypeError) return "type_error";
    if (error instanceof RangeError) return "range_error";
    if (error instanceof SyntaxError) return "syntax_error";
    if (error instanceof ReferenceError) return "reference_error";
    if (error instanceof URIError) return "uri_error";
    if (error instanceof EvalError) return "eval_error";
    const aggregate = (globalThis as typeof globalThis & { AggregateError?: typeof Error }).AggregateError;
    if (aggregate && error instanceof aggregate) return "aggregate_error";
    if (error instanceof Error) return "error";
  } catch { /* A hostile proxy/getter is an unknown error; do not inspect it. */ }
  return "other";
}

function safePosition(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 1_000_000 ? value : null;
}

export function createRuntimeErrorReporter(submit: Submit, now = Date.now) {
  const seen = new WeakMap<object, number>();
  const recent = new Map<string, number>();
  return (phase: ErrorPhase, error: unknown, line?: unknown, column?: unknown): void => {
    try {
      const time = now();
      if (typeof error === "object" && error !== null) {
        const lastSeen = seen.get(error);
        if (lastSeen !== undefined && time - lastSeen < 5_000) return;
      }
      const runtime: RuntimeDiagnosticInput["runtime"] = { phase, errorKind: safeErrorKind(error), line: safePosition(line), column: safePosition(column) };
      const key = `${runtime.phase}:${runtime.errorKind}:${runtime.line}:${runtime.column}`;
      if (recent.has(key) && time - recent.get(key)! < 5_000) return;
      if (recent.size >= 32) recent.delete(recent.keys().next().value as string);
      recent.set(key, time);
      if (typeof error === "object" && error !== null) seen.set(error, time);
      // Include only our new closed object. No message/name/stack/URL/reason copying.
      const result = submit({ runtime });
      if (result instanceof Promise) void result.catch(() => {});
    } catch { /* Reporting must neither throw nor recursively report itself. */ }
  };
}

// Keep only bounded safe codes in this WebView. No identities, error text,
// persistence or external delivery is involved.
const localRuntimeEvents: RuntimeDiagnosticInput[] = [];
const localRuntimeListeners = new Set<(input: RuntimeDiagnosticInput) => void>();
export function getLocalRuntimeErrors(): RuntimeDiagnosticInput[] {
  return localRuntimeEvents.map(({ runtime }) => ({ runtime: { ...runtime } }));
}
export function subscribeLocalRuntimeErrors(listener: (input: RuntimeDiagnosticInput) => void): () => void {
  localRuntimeListeners.add(listener);
  for (const input of getLocalRuntimeErrors()) {
    try { listener(input); }
    catch { /* A broken notification view must not fail application startup. */ }
  }
  return () => localRuntimeListeners.delete(listener);
}
export const reportRuntimeError = createRuntimeErrorReporter(input => {
  if (localRuntimeEvents.length >= 32) localRuntimeEvents.shift();
  localRuntimeEvents.push(input);
  for (const listener of localRuntimeListeners) {
    try { listener({ runtime: { ...input.runtime } }); }
    catch { /* One broken view must not prevent local error capture. */ }
  }
});

export function installRuntimeErrorHandlers(target: Pick<Window, "addEventListener" | "removeEventListener">, report = reportRuntimeError): () => void {
  const capture = { capture: true };
  const onError = (event: ErrorEvent) => {
    report("runtime_error", event.error, event.lineno, event.colno);
    event.preventDefault();
  };
  const onRejection = (event: PromiseRejectionEvent) => {
    report("unhandled_rejection", event.reason);
    event.preventDefault();
  };
  target.addEventListener("error", onError as EventListener, capture);
  target.addEventListener("unhandledrejection", onRejection as EventListener);
  return () => {
    target.removeEventListener("error", onError as EventListener, capture);
    target.removeEventListener("unhandledrejection", onRejection as EventListener);
  };
}
