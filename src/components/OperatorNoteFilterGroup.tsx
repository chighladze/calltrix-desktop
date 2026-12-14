import { clsx } from "clsx";
import type { OperatorNote, OperatorNoteFilter } from "../types";

const FILTERS: Array<{ value: OperatorNoteFilter; label: string }> = [
  { value: "open", label: "Open" },
  { value: "completed", label: "Completed" },
  { value: "all", label: "All" },
];

interface Props {
  notes: OperatorNote[];
  value: OperatorNoteFilter;
  onChange: (value: OperatorNoteFilter) => void;
}

export function OperatorNoteFilterGroup({ notes, value, onChange }: Props) {
  const openCount = notes.filter((note) => !note.completedAt).length;
  const completedCount = notes.length - openCount;

  return (
    <div
      role="group"
      className="mt-2 grid grid-cols-3 gap-1 rounded-xl border border-white/5 bg-surface-900/70 p-1"
      aria-label="Note status filter"
    >
      {FILTERS.map((item) => {
        const active = value === item.value;
        const count =
          item.value === "open"
            ? openCount
            : item.value === "completed"
              ? completedCount
              : notes.length;
        return (
          <button
            key={item.value}
            type="button"
            onClick={() => onChange(item.value)}
            aria-pressed={active}
            className={clsx(
              "flex h-7 items-center justify-center gap-1 rounded-lg text-[10px] font-medium transition-colors focus:outline-none focus:ring-2 focus:ring-primary-400/50",
              active
                ? "bg-white/10 text-white shadow-sm"
                : "text-surface-500 hover:bg-white/5 hover:text-surface-200"
            )}
          >
            {item.label}
            <span
              className={clsx(
                "min-w-4 rounded-full px-1 text-[9px] tabular-nums",
                active ? "bg-primary-500/25 text-primary-200" : "bg-white/5"
              )}
            >
              {count > 99 ? "99+" : count}
            </span>
          </button>
        );
      })}
    </div>
  );
}
