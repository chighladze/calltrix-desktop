import { Check, ChevronDown, Clock, Copy, Download, Info, MessageCircle, NotebookPen, Phone, PhoneIncoming, PhoneMissed, PhoneOutgoing, Settings, Trash2, UserPlus } from "lucide-react";
import { useEffect, useId, useRef, useState, type RefObject } from "react";
import { useNavigate } from "react-router-dom";
import { useCallHistory } from "../hooks/useCallHistory";
import { filterHistoryRecords } from "../utils/historySearch";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { CompletedCallReportSection } from "../components/CompletedCallReportSection";
import { ContactDialog } from "../components/ContactDialog";
import { ContextMenu, type MenuItem } from "../components/ContextMenu";
import { DialerDialog } from "../components/DialerDialog";
import { RowActionMenu, type RowActionItem } from "../components/RowActionMenu";
import { Checkbox as FormCheckbox } from "../components/settings/FormWidgets";
import { useCallStore } from "../store";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import type { AppSettings, CallRecord, Contact } from "../types";
import { callApi, contactApi, dataApi, notesApi, settingsApi } from "../utils/api";
import { copyTextToClipboard } from "../utils/clipboard";
import { formatHistoryDialCandidate } from "../utils/historyDialNumber";
import {
  formatHistoryDateTimeLabel,
  formatHistoryDuration,
  formatHistoryTime,
  getHistoryStatusLabel,
  groupHistoryRecords,
  millisecondsUntilNextLocalDay,
} from "../utils/historyPresentation";
import { resolveOperatorNoteSubjectName } from "../utils/operatorNotes";
import { startOutgoingCall } from "../utils/outgoingCall";

function normalizePhone(value: string): string {
  return value.replace(/[\s\-().]/g, "").trim();
}

function buildPhoneLookupKeys(value: string): string[] {
  const normalized = normalizePhone(value);
  const digitsOnly = normalized.replace(/\D/g, "");
  const keys = new Set<string>();

  if (normalized) keys.add(normalized);
  if (digitsOnly) {
    keys.add(digitsOnly);
    if (digitsOnly.startsWith("00")) {
      keys.add(digitsOnly.slice(2));
    }
    const noLeadingZeros = digitsOnly.replace(/^0+/, "");
    if (noLeadingZeros) {
      keys.add(noLeadingZeros);
    }
  }

  return [...keys];
}

function buildContactNameIndex(contacts: Contact[]): Map<string, string> {
  const index = new Map<string, string>();

  for (const contact of contacts) {
    const name = contact.name?.trim();
    if (!name) continue;

    const numbers = [contact.number, contact.phone, contact.mobile];
    for (const number of numbers) {
      for (const key of buildPhoneLookupKeys(number || "")) {
        if (!index.has(key)) {
          index.set(key, name);
        }
      }
    }
  }

  return index;
}

function useHistoryReferenceNow(): Date {
  const [historyNow, setHistoryNow] = useState(() => new Date());

  useEffect(() => {
    let rolloverTimer: ReturnType<typeof setTimeout> | null = null;

    const scheduleRollover = () => {
      const now = new Date();
      rolloverTimer = setTimeout(() => {
        setHistoryNow(new Date());
        scheduleRollover();
      }, millisecondsUntilNextLocalDay(now) + 50);
    };
    const handleVisibilityChange = () => {
      if (document.hidden) return;
      if (rolloverTimer) clearTimeout(rolloverTimer);
      setHistoryNow(new Date());
      scheduleRollover();
    };

    scheduleRollover();
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      if (rolloverTimer) clearTimeout(rolloverTimer);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, []);

  return historyNow;
}

export function CallHistoryPage() {
  const navigate = useNavigate();
  const setGlobalSettings = useAppStore((state) => state.setSettings);
  const globalSettings = useAppStore((state) => state.settings);
  const { records, setRecords, loading, error: loadError, refresh: loadHistory, invalidate: invalidateHistory } = useCallHistory();
  const [searchQuery, setSearchQuery] = useState("");
  const [contacts, setContacts] = useState<Contact[]>([]);
  const [addContactNumber, setAddContactNumber] = useState<string | null>(null);
  const [showClearConfirm, setShowClearConfirm] = useState(false);
  const [clearBusy, setClearBusy] = useState(false);
  const [clearError, setClearError] = useState<string | null>(null);
  const [settings, setSettings] = useState<AppSettings | null>(() => globalSettings);
  const [openDetailsId, setOpenDetailsId] = useState<string | null>(null);
  const [showHistorySettings, setShowHistorySettings] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<CallRecord | null>(null);
  const [deleteBusy, setDeleteBusy] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const historyHeadingRef = useRef<HTMLHeadingElement | null>(null);
  const historyReferenceNow = useHistoryReferenceNow();

  useEffect(() => {
    loadContacts();
    settingsApi.get().then((loadedSettings) => {
      setSettings(loadedSettings);
      setGlobalSettings(loadedSettings);
    }).catch(console.error);
  }, [setGlobalSettings]);

  useEffect(() => {
    if (!settings && globalSettings) {
      setSettings(globalSettings);
    }
  }, [globalSettings, settings]);

  useEffect(() => {
    const handleWindowBlur = () => setOpenDetailsId(null);
    const handleVisibilityChange = () => {
      if (document.hidden) {
        setOpenDetailsId(null);
      }
    };

    window.addEventListener("blur", handleWindowBlur);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      window.removeEventListener("blur", handleWindowBlur);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, []);

  function loadContacts() {
    contactApi.getAll().then(setContacts).catch(console.error);
  }

  function handleClearAll() {
    setClearError(null);
    setShowClearConfirm(true);
  }

  async function doClearAll() {
    if (clearBusy) return;

    setClearBusy(true);
    setClearError(null);
    try {
      await callApi.clearHistory();
      invalidateHistory();
      setRecords([]);
      setShowClearConfirm(false);
    } catch {
      setClearError("Call history could not be cleared. Please try again.");
    } finally {
      setClearBusy(false);
    }
  }

  async function confirmDelete() {
    if (!pendingDelete || deleteBusy) return;

    setDeleteBusy(true);
    setDeleteError(null);
    try {
      await callApi.deleteRecord(pendingDelete.id);
      invalidateHistory();
      setRecords((current) =>
        current.filter((record) => record.id !== pendingDelete.id),
      );
      setPendingDelete(null);
    } catch {
      setDeleteError("The call entry could not be deleted. Please try again.");
    } finally {
      setDeleteBusy(false);
    }
  }

  const updateSettings = async (patch: Partial<AppSettings>) => {
    if (!settings) return;
    const next = { ...settings, ...patch };
    setSettings(next);
    try {
      const savedSettings = await settingsApi.patch(patch);
      setSettings(savedSettings);
      setGlobalSettings(savedSettings);
    } catch (err) {
      console.error("Failed to update settings:", err);
      setSettings(settings);
    }
  };

  const contactNameIndex = buildContactNameIndex(contacts);
  const resolveContactName = (phoneNumber: string): string | null => {
    for (const key of buildPhoneLookupKeys(phoneNumber)) {
      const match = contactNameIndex.get(key);
      if (match) {
        return match;
      }
    }
    return null;
  };

  const detailsRecord = openDetailsId ? records.find((record) => record.id === openDetailsId) ?? null : null;
  const detailsDisplayName = detailsRecord
    ? resolveContactName(detailsRecord.remoteNumber) || detailsRecord.remoteName || detailsRecord.remoteNumber
    : "";
  const visibleRecords = filterHistoryRecords(records, searchQuery, resolveContactName);
  const groupedRecords = groupHistoryRecords(
    visibleRecords,
    settings?.historyShowDate ?? true,
    historyReferenceNow,
  );
  const pendingDeleteName = pendingDelete
    ? resolveContactName(pendingDelete.remoteNumber) ||
      pendingDelete.remoteName ||
      pendingDelete.remoteNumber ||
      "Unknown"
    : "";

  return (
    <div className="flex flex-col h-full">
      <div className="px-2 sm:px-4 md:px-6 pt-2 sm:pt-3 pb-1 sm:pb-2">
        <div className="responsive-list">
          <div className="flex items-center justify-between gap-2 flex-wrap">
            <h1
              ref={historyHeadingRef}
              tabIndex={-1}
              className="rounded-md text-xs sm:text-sm md:text-base font-semibold text-surface-300 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-400/60"
            >
              Call History
            </h1>
            <div className="flex items-center gap-2 sm:gap-3 flex-wrap justify-end">
              <button
                type="button"
                onClick={() => {
                  if (settings) setShowHistorySettings(true);
                }}
                disabled={!settings}
                aria-label={settings ? "History settings" : "History settings unavailable"}
                className="rounded-lg p-1.5 text-surface-500 transition-colors hover:bg-white/5 hover:text-primary-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-400/60 disabled:cursor-not-allowed disabled:opacity-40"
                title={settings ? "History settings" : "Settings are still loading"}
              >
                <Settings aria-hidden="true" className="w-3 h-3 sm:w-4 sm:h-4 md:w-5 md:h-5" />
              </button>
              {records.length > 0 && (
                <>
                  <button
                    type="button"
                    aria-label="Export call history"
                    onClick={async () => {
                      try {
                        const { save } = await import("@tauri-apps/plugin-dialog");
                        const path = await save({
                          defaultPath: "call_history.csv",
                          filters: [{ name: "CSV", extensions: ["csv"] }],
                        });
                        if (path) {
                          const count = await dataApi.exportCallHistory(path);
                          alert(`Exported ${count} call records`);
                        }
                      } catch (err) {
                        console.error("Export failed:", err);
                      }
                    }}
                    className="rounded-lg p-1.5 text-surface-500 transition-colors hover:bg-white/5 hover:text-accent-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent-400/60"
                    title="Export"
                  >
                    <Download aria-hidden="true" className="w-3 h-3 sm:w-4 sm:h-4 md:w-5 md:h-5" />
                  </button>
                  <button
                    type="button"
                    aria-label="Clear call history"
                    onClick={handleClearAll}
                    className="rounded-lg p-1.5 text-surface-500 transition-colors hover:bg-danger-500/10 hover:text-danger-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-danger-400/60"
                    title="Clear all"
                  >
                    <Trash2 aria-hidden="true" className="w-3 h-3 sm:w-4 sm:h-4 md:w-5 md:h-5" />
                  </button>
                </>
              )}
            </div>
          </div>
        </div>
      </div>

      <div className="px-2 sm:px-4 md:px-6 pb-2">
        <div className="responsive-list">
          <input type="search" value={searchQuery} onChange={event => setSearchQuery(event.target.value)}
            aria-label="Search recent call history" placeholder="Search latest 100 calls…"
            className="w-full rounded-xl border border-white/10 bg-white/5 px-3 py-2 text-sm text-white outline-none focus-visible:ring-2 focus-visible:ring-accent-400/60" />
          {loadError && <div role="alert" className="mt-2 text-xs text-danger-300">{loadError} <button type="button" onClick={() => void loadHistory()} className="underline">Retry</button></div>}
        </div>
      </div>
      <div className="flex-1 overflow-y-auto px-2 sm:px-4 md:px-6">
        <div className="responsive-list">
          {loading ? (
            <div className="flex items-center justify-center h-32 sm:h-48">
              <div className="w-6 h-6 sm:w-8 sm:h-8 border-2 border-accent-400 border-t-transparent rounded-full animate-spin" />
            </div>
          ) : visibleRecords.length === 0 ? (
            searchQuery.trim() ? <p className="py-8 text-center text-sm text-surface-400">No matching recent calls.</p> : <EmptyState />
          ) : (
            <div className="space-y-3 pb-4">
              {groupedRecords.map((group) => (
                <section key={group.key} aria-label={group.label || "Call history"}>
                  {group.label && (
                    <h2 className="mb-1.5 px-1 text-[10px] font-semibold uppercase tracking-[0.16em] text-surface-500">
                      {group.label}
                    </h2>
                  )}
                  <div className="space-y-1">
                    {group.records.map((record) => {
                      const matchedContactName = resolveContactName(record.remoteNumber);
                      const noteSubjectName = resolveOperatorNoteSubjectName(
                        matchedContactName,
                        record.remoteName,
                      );
                      const resolvedName =
                        noteSubjectName || record.remoteNumber || "Unknown";
                      return (
                        <CallRecordItem
                          key={record.id}
                          record={record}
                          settings={settings}
                          displayName={resolvedName}
                          noteSubjectName={noteSubjectName}
                          onOpenDetails={() => setOpenDetailsId(record.id)}
                          onDelete={(item) => {
                            setDeleteError(null);
                            setPendingDelete(item);
                          }}
                          onAddContact={(number) => setAddContactNumber(number)}
                          onNavigateToDialer={() => navigate("/")}
                        />
                      );
                    })}
                  </div>
                </section>
              ))}
            </div>
          )}
        </div>
      </div>

      {/* Add contact dialog */}
      {addContactNumber && (
        <ContactDialog
          initialNumber={addContactNumber}
          onClose={() => setAddContactNumber(null)}
          onSaved={() => {
            setAddContactNumber(null);
            loadHistory();
            loadContacts();
          }}
          returnFocusRef={historyHeadingRef}
        />
      )}

      {detailsRecord && (
        <CallDetailsDialog
          record={detailsRecord}
          displayName={detailsDisplayName}
          settings={settings}
          returnFocusRef={historyHeadingRef}
          onClose={() => setOpenDetailsId(null)}
        />
      )}

      {showHistorySettings && (
        <HistorySettingsDialog
          settings={settings}
          onClose={() => setShowHistorySettings(false)}
          onUpdateSettings={updateSettings}
        />
      )}

      <ConfirmDialog
        isOpen={showClearConfirm}
        title="Clear History"
        message="Are you sure you want to delete all call logs? This action cannot be undone."
        confirmLabel="Clear All"
        onConfirm={() => void doClearAll()}
        onCancel={() => {
          if (clearBusy) return;
          setShowClearConfirm(false);
          setClearError(null);
        }}
        type="danger"
        busy={clearBusy}
        errorMessage={clearError}
        returnFocusRef={historyHeadingRef}
      />
      <ConfirmDialog
        isOpen={!!pendingDelete}
        title="Delete this call entry?"
        message={
          pendingDelete
            ? `The call with ${pendingDeleteName} on ${formatHistoryDateTimeLabel(
                pendingDelete.startedAt,
                settings?.timeFormat ?? "24h",
              )} will be removed from history. This action cannot be undone.`
            : ""
        }
        confirmLabel="Delete"
        onConfirm={() => void confirmDelete()}
        onCancel={() => {
          if (deleteBusy) return;
          setPendingDelete(null);
          setDeleteError(null);
        }}
        type="danger"
        busy={deleteBusy}
        errorMessage={deleteError}
        returnFocusRef={historyHeadingRef}
      />
    </div>
  );
}

function CallRecordItem({
  record,
  settings,
  displayName,
  noteSubjectName,
  onOpenDetails,
  onDelete,
  onAddContact,
  onNavigateToDialer,
}: {
  record: CallRecord;
  settings: AppSettings | null;
  displayName: string;
  noteSubjectName: string | null;
  onOpenDetails: () => void;
  onDelete: (record: CallRecord) => void;
  onAddContact: (number: string) => void;
  onNavigateToDialer: () => void;
}) {
  const navigate = useNavigate();
  const setDialInput = useCallStore((s) => s.setDialInput);
  const accounts = useAccountStore((s) => s.accounts);
  const selectedAccountId = useAccountStore((s) => s.selectedAccountId);
  const [copiedNumber, setCopiedNumber] = useState(false);
  const [showCallDialog, setShowCallDialog] = useState(false);
  const [noteWindowBusy, setNoteWindowBusy] = useState(false);
  const [noteWindowError, setNoteWindowError] = useState<string | null>(null);
  const copyFeedbackTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const noteWindowBusyRef = useRef(false);
  const canCopyNumber = record.remoteNumber.trim().length > 0;
  const messagingDisabled = settings?.disableMessaging ?? false;

  useEffect(() => () => {
    if (copyFeedbackTimer.current) clearTimeout(copyFeedbackTimer.current);
  }, []);

  async function handleCall(targetNumber: string): Promise<{ ok: boolean; error?: string }> {
    const originalAccount = accounts.find((account) => account.id === record.accountId);
    const selectedAccount = accounts.find((account) => account.id === selectedAccountId);
    const account = originalAccount || selectedAccount || accounts.find((item) => item.enabled);
    const result = startOutgoingCall({ number: targetNumber, accountId: account?.id, remoteName: record.remoteName });
    if (result.ok) {
      setDialInput(targetNumber.trim());
      onNavigateToDialer();
    }
    return result;
  }

  function handleMessage() {
    const number = record.remoteNumber.trim();
    if (!number || messagingDisabled) return;
    navigate(`/messages?number=${encodeURIComponent(number)}`);
  }

  async function handleCopyNumber() {
    if (!await copyTextToClipboard(record.remoteNumber)) return;

    setCopiedNumber(true);
    if (copyFeedbackTimer.current) clearTimeout(copyFeedbackTimer.current);
    copyFeedbackTimer.current = setTimeout(() => {
      setCopiedNumber(false);
      copyFeedbackTimer.current = null;
    }, 1500);
  }

  async function handleAddNote() {
    if (noteWindowBusyRef.current) return;
    noteWindowBusyRef.current = true;
    setNoteWindowBusy(true);
    try {
      await notesApi.openWindow({
        callRecordId: record.id,
        accountId: record.accountId || null,
        subjectName: noteSubjectName,
        subjectNumber: record.remoteNumber.trim() || null,
      });
      setNoteWindowError(null);
    } catch {
      setNoteWindowError("Could not open Notes. Please try again.");
    } finally {
      noteWindowBusyRef.current = false;
      setNoteWindowBusy(false);
    }
  }

  const statusLabel = getHistoryStatusLabel(record);
  const timeFormat = settings?.timeFormat ?? "24h";
  const timeLabel = formatHistoryTime(record.startedAt, timeFormat);
  const fullDateTimeLabel = formatHistoryDateTimeLabel(record.startedAt, timeFormat);
  const displaySubline = [
    record.remoteNumber.trim() || "Unknown",
    statusLabel,
    record.durationSecs > 0 ? formatHistoryDuration(record.durationSecs) : null,
  ]
    .filter(Boolean)
    .join(" · ");

  const icon =
    record.callType === "incoming" ? (
      <PhoneIncoming aria-hidden="true" size={16} className="text-primary-400" />
    ) : record.callType === "outgoing" ? (
      <PhoneOutgoing aria-hidden="true" size={16} className="text-accent-400" />
    ) : (
      <PhoneMissed aria-hidden="true" size={16} className="text-danger-400" />
    );

  const actionItems: RowActionItem[] = [
    {
      id: "message",
      label: "Message",
      ariaLabel: `Message ${displayName} at ${record.remoteNumber || "unknown number"}`,
      icon: <MessageCircle className="h-3.5 w-3.5" />,
      onSelect: handleMessage,
      disabled: messagingDisabled || !canCopyNumber,
    },
    {
      id: "add-note",
      label: "Add note",
      ariaLabel: `Add a note for the call with ${displayName}`,
      icon: <NotebookPen className="h-3.5 w-3.5" />,
      onSelect: handleAddNote,
      disabled: noteWindowBusy,
    },
    {
      id: "copy-number",
      label: copiedNumber ? "Number copied" : "Copy number",
      ariaLabel: copiedNumber
        ? `Number for ${displayName} copied`
        : `Copy number for ${displayName}`,
      icon: copiedNumber ? (
        <Check className="h-3.5 w-3.5" />
      ) : (
        <Copy className="h-3.5 w-3.5" />
      ),
      onSelect: handleCopyNumber,
      disabled: !canCopyNumber,
    },
    {
      id: "add-to-contacts",
      label: "Add to contacts",
      ariaLabel: `Add ${displayName} to contacts`,
      icon: <UserPlus className="h-3.5 w-3.5" />,
      onSelect: () => onAddContact(record.remoteNumber),
      disabled: !canCopyNumber,
    },
    {
      id: "call-details",
      label: "Call details",
      ariaLabel: `View details for the call with ${displayName}`,
      icon: <Info className="h-3.5 w-3.5" />,
      onSelect: onOpenDetails,
    },
    {
      id: "delete",
      label: "Delete call entry",
      ariaLabel: `Delete the call entry with ${displayName}`,
      icon: <Trash2 className="h-3.5 w-3.5" />,
      onSelect: () => onDelete(record),
      danger: true,
      separator: true,
    },
  ];
  const contextMenuItems: MenuItem[] = [
    { label: "Call", onClick: () => setShowCallDialog(true) },
    ...actionItems.map((item) => ({
      label: item.label,
      onClick: () => void item.onSelect(),
      danger: item.danger,
      disabled: item.disabled,
      separator: item.separator,
    })),
  ];

  return (
    <>
      <ContextMenu items={contextMenuItems}>
        <div className="mb-1 grid min-h-[4.25rem] grid-cols-[minmax(0,1fr)_auto] items-center gap-1.5 rounded-xl border border-white/5 bg-white/[0.025] px-2 py-2 backdrop-blur-sm transition-colors hover:border-white/10 hover:bg-white/[0.045]">
          <button
            type="button"
            onClick={onOpenDetails}
            aria-label={`View details for ${statusLabel.toLowerCase()} call with ${displayName}, ${fullDateTimeLabel}`}
            className="grid min-w-0 grid-cols-[2.25rem_minmax(0,1fr)] items-center gap-2 rounded-lg text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-400/60"
          >
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-white/10 bg-white/5 shadow-inner">
              {icon}
            </span>
            <span className="min-w-0">
              <span className="flex min-w-0 items-baseline gap-1.5">
                <span
                  className="min-w-0 flex-1 truncate text-sm font-semibold leading-tight text-white"
                  title={displayName}
                >
                  {displayName}
                </span>
                <time
                  dateTime={record.startedAt}
                  aria-label={fullDateTimeLabel}
                  title={fullDateTimeLabel}
                  className="shrink-0 text-[10px] font-semibold tabular-nums tracking-wide text-surface-300"
                >
                  {timeLabel}
                </time>
              </span>
              <span
                className="mt-1 block truncate text-[10px] tracking-normal text-surface-400"
                title={displaySubline}
              >
                {displaySubline}
              </span>
            </span>
          </button>

          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              onClick={() => setShowCallDialog(true)}
              aria-label={`Call ${displayName} at ${record.remoteNumber || "unknown number"}`}
              title={`Call ${displayName}`}
              className="inline-flex h-9 w-9 shrink-0 touch-manipulation items-center justify-center rounded-xl border border-white/10 bg-white/5 text-surface-300 transition-colors hover:border-success-400/50 hover:bg-success-500/15 hover:text-success-300 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-success-400/60 [@media(pointer:coarse)]:h-11 [@media(pointer:coarse)]:w-11"
            >
              <Phone aria-hidden="true" className="h-4 w-4" />
            </button>
            <RowActionMenu
              label={`More actions for the call with ${displayName}`}
              items={actionItems}
            />
          </div>
        </div>
      </ContextMenu>

      {noteWindowError && (
        <p
          role="alert"
          className="-mt-0.5 mb-1 px-2 text-right text-[9px] text-danger-300"
        >
          {noteWindowError}
        </p>
      )}

      {showCallDialog && (
        <HistoryCallDialog
          displayName={displayName}
          initialNumber={record.remoteNumber}
          onClose={() => setShowCallDialog(false)}
          onCall={handleCall}
        />
      )}
    </>
  );
}

function HistoryCallDialog({
  displayName,
  initialNumber,
  onClose,
  onCall,
}: {
  displayName: string;
  initialNumber: string;
  onClose: () => void;
  onCall: (number: string) => Promise<{ ok: boolean; error?: string }>;
}) {
  const [number, setNumber] = useState(() => formatHistoryDialCandidate(initialNumber));
  const numberId = useId();
  const [calling, setCalling] = useState(false);
  const [error, setError] = useState("");

  async function handleSubmit() {
    const target = number.trim();
    if (!target) {
      setError("Enter a number");
      return;
    }

    setCalling(true);
    setError("");
    try {
      const result = await onCall(target);
      if (result.ok) {
        onClose();
      } else {
        setError(result.error || "Call could not be started");
        setCalling(false);
      }
    } catch {
      setError("Call could not be started");
      setCalling(false);
    }
  }

  return (
    <DialerDialog title="Call Number" onClose={onClose}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void handleSubmit();
        }}
        className="space-y-3"
      >
        <p className="truncate text-xs text-surface-400" title={displayName}>{displayName}</p>
        <div>
          <label htmlFor={numberId} className="mb-1 block text-[11px] font-medium text-surface-400">Number</label>
          <input
            id={numberId}
            type="tel"
            inputMode="tel"
            autoComplete="off"
            value={number}
            onChange={(event) => {
              setNumber(event.target.value);
              setError("");
            }}
            className="input text-center text-base tracking-wider"
            data-dialog-initial-focus="true"
          />
          {error && (
            <p className="mt-2 text-center text-[11px] text-danger-400" role="alert">
              {error}
            </p>
          )}
        </div>
        <div className="flex gap-2 border-t border-white/10 pt-3">
          <button type="button" onClick={onClose} className="flex-1 rounded-xl border border-white/10 bg-white/5 py-2 text-xs text-surface-300 hover:bg-white/10">Cancel</button>
          <button type="submit" disabled={!number.trim() || calling} className="flex flex-1 items-center justify-center gap-1.5 rounded-xl bg-success-600 py-2 text-xs font-semibold text-white hover:bg-success-500 disabled:opacity-40">
            <Phone className="h-3.5 w-3.5" />
            {calling ? "Calling..." : "Call"}
          </button>
        </div>
      </form>
    </DialerDialog>
  );
}

function CallDetailsDialog({
  record,
  displayName,
  settings,
  returnFocusRef,
  onClose,
}: {
  record: CallRecord;
  displayName: string;
  settings: AppSettings | null;
  returnFocusRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return (
    <DialerDialog title="Call Details" onClose={onClose} returnFocusRef={returnFocusRef} maxWidthClass="max-w-[380px]">
        <div className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-2 text-xs items-start">
          <span className="text-surface-400">Name</span>
          <span className="text-white font-medium text-right break-words select-text cursor-text">{displayName || "Unknown"}</span>

          <span className="text-surface-400">Number</span>
          <span className="text-white text-right break-all select-text cursor-text">{record.remoteNumber || "Unknown"}</span>

          <span className="text-surface-400">Time</span>
          <span className="text-surface-200 text-right select-text cursor-text">
            {formatHistoryDateTimeLabel(
              record.startedAt,
              settings?.timeFormat ?? "24h",
            )}
          </span>

          <span className="text-surface-400">Duration</span>
          <span className="text-surface-200 text-right tabular-nums select-text cursor-text">
            {formatHistoryDuration(record.durationSecs)}
          </span>

          <span className="text-surface-400">Status</span>
          <span className="text-surface-200 text-right select-text cursor-text">
            {getHistoryStatusLabel(record)}
          </span>
        </div>
        <CompletedCallReportSection recordId={record.id} />
    </DialerDialog>
  );
}

function HistorySettingsDialog({
  settings,
  onClose,
  onUpdateSettings,
}: {
  settings: AppSettings | null;
  onClose: () => void;
  onUpdateSettings: (patch: Partial<AppSettings>) => Promise<void>;
}) {
  const [timeMenuOpen, setTimeMenuOpen] = useState(false);
  const timeFormat = settings?.timeFormat ?? "24h";

  return (
    <DialerDialog title="History Settings" onClose={onClose}>
      <div className="space-y-3">
        <div className="relative">
          <label className="block text-[11px] text-surface-400 mb-1">Time format</label>
          <button
            type="button"
            onClick={() => setTimeMenuOpen((prev) => !prev)}
            className="w-full bg-white/5 border border-white/10 text-xs rounded-lg px-2.5 py-2 text-surface-200 hover:bg-white/10 hover:border-white/20 focus:outline-none focus:border-accent-400 transition-colors inline-flex items-center justify-between"
          >
            <span>{timeFormat === "12h" ? "12-hour" : "24-hour"}</span>
            <ChevronDown className={`w-3.5 h-3.5 text-surface-400 transition-transform ${timeMenuOpen ? "rotate-180" : ""}`} />
          </button>

          {timeMenuOpen && (
            <div className="mt-1 rounded-lg border border-white/10 bg-surface-850 shadow-[0_12px_30px_-12px_rgba(0,0,0,0.85)] overflow-hidden">
              <button
                type="button"
                onClick={() => {
                  setTimeMenuOpen(false);
                  void onUpdateSettings({ timeFormat: "24h" });
                }}
                className={`w-full text-left px-2.5 py-2 text-xs transition-colors ${timeFormat === "24h" ? "text-white bg-white/10" : "text-surface-200 hover:bg-white/10"}`}
              >
                24-hour
              </button>
              <button
                type="button"
                onClick={() => {
                  setTimeMenuOpen(false);
                  void onUpdateSettings({ timeFormat: "12h" });
                }}
                className={`w-full text-left px-2.5 py-2 text-xs transition-colors ${timeFormat === "12h" ? "text-white bg-white/10" : "text-surface-200 hover:bg-white/10"}`}
              >
                12-hour
              </button>
            </div>
          )}
        </div>

        <div className="pt-1">
          <FormCheckbox
            label="Show date"
            checked={settings?.historyShowDate ?? true}
            onChange={(v) => {
              void onUpdateSettings({ historyShowDate: v });
            }}
          />
        </div>
      </div>
    </DialerDialog>
  );
}

function EmptyState() {
  return (
    <div className="flex flex-col items-center justify-center h-24 sm:h-32 md:h-40 text-surface-500">
      <Clock size={24} className="mb-1.5 sm:mb-2 text-surface-600 sm:w-8 sm:h-8 md:w-10 md:h-10" />
      <p className="text-xs sm:text-sm md:text-base">No call history</p>
      <p className="text-[10px] sm:text-xs md:text-sm text-surface-600 mt-0.5 sm:mt-1">
        Your calls will appear here
      </p>
    </div>
  );
}
