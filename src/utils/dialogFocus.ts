type FocusTarget = Pick<HTMLElement, "focus" | "isConnected">;

export function restoreDialogFocus(
  previous: FocusTarget | null,
  fallback: FocusTarget | null
): void {
  const target = previous?.isConnected ? previous : fallback?.isConnected ? fallback : null;
  target?.focus();
}
