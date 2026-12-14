const STORAGE_QUOTA_ERROR = "Operator note storage quota reached";

export function getOperatorNoteSaveError(error: unknown): string {
  const message =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : null;

  if (message === STORAGE_QUOTA_ERROR) {
    return "Note storage is full. Delete completed notes, then try again.";
  }

  return "Could not save the note. Your draft is still here.";
}
