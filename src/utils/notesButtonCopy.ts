export function getNotesButtonCopy(
  dueCount: number,
  loading: boolean,
  unavailable: boolean,
  isOpen: boolean,
): { title: string; ariaLabel: string } {
  const reminderLabel = dueCount === 1 ? "reminder" : "reminders";
  const action = isOpen ? "Close Notes" : "Open Notes";

  if (unavailable) {
    return dueCount > 0
      ? {
          title: `${action}; status refresh unavailable; last known ${dueCount} due ${reminderLabel}`,
          ariaLabel: `${action}; status refresh unavailable; last known ${dueCount} due ${reminderLabel}`,
        }
      : {
          title: `${action}; reminder status unavailable`,
          ariaLabel: `${action}; reminder status unavailable`,
        };
  }
  if (dueCount > 0) {
    return {
      title: `${action}; ${dueCount} due ${reminderLabel}`,
      ariaLabel: `${action}, ${dueCount} due ${reminderLabel}`,
    };
  }
  return {
    title: isOpen ? "Close Notes & reminders" : "Notes & reminders",
    ariaLabel: loading
      ? `${action} and reminders; checking reminder status`
      : `${action} and reminders`,
  };
}
