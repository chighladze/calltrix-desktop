export const MAX_DIAL_TARGET_CHARACTERS = 64;

export function limitDialTarget(value: string): string {
  return Array.from(value).slice(0, MAX_DIAL_TARGET_CHARACTERS).join("");
}

export function shouldUseNativeTailEditor(
  focused: boolean,
  selectionStart: number,
  selectionEnd: number,
  valueLength: number,
): boolean {
  return (
    focused &&
    valueLength > 16 &&
    (selectionStart < valueLength || selectionEnd < valueLength)
  );
}
