interface TitleBarDoubleClickEvent {
  button: number;
}

export function isPrimaryTitleBarDoubleClick(
  event: TitleBarDoubleClickEvent,
): boolean {
  return event.button === 0;
}
