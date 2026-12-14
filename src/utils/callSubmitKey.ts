interface CallSubmitKey {
  key: string;
  repeat: boolean;
  isComposing: boolean;
}

export function shouldSubmitCallFromKey({
  key,
  repeat,
  isComposing,
}: CallSubmitKey): boolean {
  return key === "Enter" && !repeat && !isComposing;
}
