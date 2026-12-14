export interface OperatorNotePreview {
  text: string;
  truncated: boolean;
}

export function getOperatorNotePreview(
  body: string,
  maxCharacters = 320,
): OperatorNotePreview {
  const characters = Array.from(body);
  if (characters.length <= maxCharacters) {
    return { text: body, truncated: false };
  }

  const candidate = characters.slice(0, maxCharacters).join("");
  const minimumBreak = Math.floor(maxCharacters * 0.65);
  const lastWhitespace = Math.max(
    candidate.lastIndexOf(" "),
    candidate.lastIndexOf("\n"),
    candidate.lastIndexOf("\t"),
  );
  const breakAt =
    lastWhitespace >= minimumBreak ? lastWhitespace : candidate.length;

  return {
    text: candidate.slice(0, breakAt).trimEnd(),
    truncated: true,
  };
}
