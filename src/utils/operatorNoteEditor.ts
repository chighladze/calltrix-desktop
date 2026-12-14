export interface OperatorNoteDraftSnapshot {
  body: string;
  reminderEnabled: boolean;
  dateValue: string;
  timeValue: string;
}

export function isOperatorNoteDraftDirty(
  initial: OperatorNoteDraftSnapshot,
  current: OperatorNoteDraftSnapshot,
): boolean {
  return (
    initial.body !== current.body ||
    initial.reminderEnabled !== current.reminderEnabled ||
    initial.dateValue !== current.dateValue ||
    initial.timeValue !== current.timeValue
  );
}
