import { listen } from "@tauri-apps/api/event";
import { clsx } from "clsx";
import {
  AlertTriangle,
  Bell,
  BellOff,
  CalendarClock,
  Check,
  CheckCircle2,
  CircleHelp,
  Clock3,
  Edit3,
  FileText,
  Link2,
  Loader2,
  Minus,
  NotebookPen,
  Pin,
  Plus,
  RotateCcw,
  Search,
  Trash2,
  UserRound,
  X,
} from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { NotesHelpDialog } from "../components/NotesHelpDialog";
import { OperatorNoteFilterGroup } from "../components/OperatorNoteFilterGroup";
import {
  OPERATOR_NOTE_COMPOSE_REQUESTED_EVENT,
  OPERATOR_NOTES_CHANGED_EVENT,
  OPERATOR_REMINDERS_DUE_EVENT,
} from "../hooks/useOperatorNoteSummary";
import type {
  OperatorNote,
  OperatorNoteContext,
  OperatorNoteFilter,
  OperatorNotePayload,
  OperatorNoteSummary,
  OperatorReminderDueEvent,
} from "../types";
import { notesApi } from "../utils/api";
import { NOTES_WINDOW_CLOSE_REQUESTED_EVENT } from "../utils/notesWindowEvents";
import {
  getLocalTimeZoneLabel,
  localDateTimeToUtc,
  utcToLocalDateTime,
} from "../utils/operatorNoteDateTime";
import {
  DELETE_OPERATOR_NOTE_CONFIRMATION,
  deriveOperatorNoteSections,
  isOperatorReminderDueEvent,
  type OperatorNoteSectionKind,
  upsertOperatorNote,
} from "../utils/operatorNotes";
import {
  isOperatorNoteDraftDirty,
  type OperatorNoteDraftSnapshot,
} from "../utils/operatorNoteEditor";
import { getOperatorNoteSaveError } from "../utils/operatorNoteErrors";
import { getOperatorNotePreview } from "../utils/operatorNotePreview";

type EditorState =
  | { mode: "create"; context: OperatorNoteContext | null }
  | { mode: "edit"; note: OperatorNote };
type DiscardAction = "editor" | "window" | null;

const SECTION_ICON: Record<OperatorNoteSectionKind, typeof Clock3> = {
  overdue: AlertTriangle,
  today: Clock3,
  upcoming: CalendarClock,
  noReminder: BellOff,
  completed: CheckCircle2,
};

export function NotesWindow() {
  const [notes, setNotes] = useState<OperatorNote[]>([]);
  const [filter, setFilter] = useState<OperatorNoteFilter>("open");
  const [query, setQuery] = useState("");
  const [clockNow, setClockNow] = useState(() => new Date());
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [windowError, setWindowError] = useState<string | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
  const [editorVersion, setEditorVersion] = useState(0);
  const [editorSaving, setEditorSaving] = useState(false);
  const [discardAction, setDiscardAction] = useState<DiscardAction>(null);
  const [queuedContexts, setQueuedContexts] = useState<OperatorNoteContext[]>([]);
  const [deleteCandidate, setDeleteCandidate] = useState<OperatorNote | null>(null);
  const [actionBusyId, setActionBusyId] = useState<string | null>(null);
  const [pinned, setPinned] = useState(false);
  const [pinBusy, setPinBusy] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [closeBusy, setCloseBusy] = useState(false);
  const mountedRef = useRef(true);
  const editorRef = useRef<EditorState | null>(null);
  const loadSequenceRef = useRef(0);
  const actionBusyRef = useRef<string | null>(null);
  const pinBusyRef = useRef(false);
  const closeBusyRef = useRef(false);
  const editorSavingRef = useRef(false);
  const editorDirtyRef = useRef(false);
  const queuedContextsRef = useRef<OperatorNoteContext[]>([]);
  const allowCloseRef = useRef(false);
  const contextConsumeInFlightRef = useRef<Promise<void> | null>(null);
  const contextConsumeQueuedRef = useRef(false);
  const newNoteButtonRef = useRef<HTMLButtonElement | null>(null);

  const handleClose = useCallback(async (): Promise<boolean> => {
    if (closeBusyRef.current) return false;
    closeBusyRef.current = true;
    allowCloseRef.current = true;
    setCloseBusy(true);
    try {
      await notesApi.closeWindow();
      return true;
    } catch {
      allowCloseRef.current = false;
      setWindowError("Could not close the Notes window.");
      return false;
    } finally {
      closeBusyRef.current = false;
      setCloseBusy(false);
    }
  }, []);

  const requestWindowClose = useCallback(() => {
    setHelpOpen(false);
    if (editorSavingRef.current) {
      setWindowError("Wait for the note to finish saving before closing.");
      return;
    }
    if (contextConsumeInFlightRef.current) {
      setWindowError("Wait for the call context to finish loading before closing.");
      return;
    }
    if (editorRef.current) {
      if (editorDirtyRef.current || queuedContextsRef.current.length > 0) {
        setDiscardAction("window");
        return;
      }
      editorRef.current = null;
      setEditor(null);
    }
    void handleClose();
  }, [handleClose]);

  useEffect(() => {
    editorRef.current = editor;
  }, [editor]);

  const loadNotes = useCallback(async () => {
    const sequence = ++loadSequenceRef.current;
    try {
      const nextNotes = await notesApi.list("all");
      if (!mountedRef.current || sequence !== loadSequenceRef.current) return;
      setNotes(nextNotes);
      setLoadError(null);
    } catch {
      if (!mountedRef.current || sequence !== loadSequenceRef.current) return;
      setLoadError("Could not load notes. Try again.");
    } finally {
      if (mountedRef.current && sequence === loadSequenceRef.current) {
        setLoading(false);
      }
    }
  }, []);

  const consumePendingContext = useCallback((): Promise<void> => {
    if (contextConsumeInFlightRef.current) {
      contextConsumeQueuedRef.current = true;
      return contextConsumeInFlightRef.current;
    }

    const request = (async () => {
      while (mountedRef.current) {
        const context = await notesApi.takePendingContext();
        if (!context) break;
        if (editorRef.current) {
          setQueuedContexts((current) => {
            const next = [...current, context];
            queuedContextsRef.current = next;
            return next;
          });
        } else {
          const nextEditor: EditorState = { mode: "create", context };
          editorRef.current = nextEditor;
          editorDirtyRef.current = false;
          setEditorVersion((current) => current + 1);
          setEditor(nextEditor);
        }
      }
    })()
      .catch(() => {
        if (mountedRef.current) {
          setWindowError("Could not prepare the note from the selected call.");
        }
      })
      .finally(() => {
        contextConsumeInFlightRef.current = null;
        if (contextConsumeQueuedRef.current) {
          contextConsumeQueuedRef.current = false;
          void consumePendingContext();
        }
      });
    contextConsumeInFlightRef.current = request;
    return request;
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void loadNotes();
    void consumePendingContext();

    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const subscribe = async () => {
      const registered: Array<() => void> = [];
      try {
        registered.push(
          await listen<OperatorNoteSummary>(OPERATOR_NOTES_CHANGED_EVENT, () => {
            void loadNotes();
          })
        );
        registered.push(
          await listen<OperatorReminderDueEvent>(OPERATOR_REMINDERS_DUE_EVENT, (event) => {
            if (isOperatorReminderDueEvent(event.payload)) {
              // Due reminders do not change note content. Reclassify the
              // visible sections now; the paired notes-changed event owns
              // the canonical database refresh.
              setClockNow(new Date());
            }
          })
        );
        registered.push(
          await listen<boolean>(OPERATOR_NOTE_COMPOSE_REQUESTED_EVENT, () => {
            void consumePendingContext();
          })
        );

        if (disposed) {
          registered.forEach((unlisten) => unlisten());
          return;
        }

        unlisteners.push(...registered);
        await Promise.all([loadNotes(), consumePendingContext()]);
      } catch (error) {
        registered.forEach((unlisten) => unlisten());
        throw error;
      }
    };

    void subscribe().catch(() => {
      if (!disposed) {
        setWindowError("Live note updates are temporarily unavailable.");
      }
    });

    return () => {
      disposed = true;
      mountedRef.current = false;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [consumePendingContext, loadNotes]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    listen(NOTES_WINDOW_CLOSE_REQUESTED_EVENT, requestWindowClose)
      .then((registeredUnlisten) => {
        if (disposed) registeredUnlisten();
        else unlisten = registeredUnlisten;
      })
      .catch(() => {
        if (!disposed) {
          setWindowError("Window toggle close is temporarily unavailable.");
        }
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [requestWindowClose]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    notesApi
      .onCloseRequested(() => {
        if (allowCloseRef.current) return;
        requestWindowClose();
      })
      .then((registeredUnlisten) => {
        if (disposed) registeredUnlisten();
        else unlisten = registeredUnlisten;
      })
      .catch(() => {
        if (!disposed) {
          setWindowError("Window close protection is temporarily unavailable.");
        }
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [requestWindowClose]);

  useEffect(() => {
    let intervalId: number | null = null;
    const refreshClock = () => setClockNow(new Date());
    const stopClock = () => {
      if (intervalId !== null) {
        window.clearInterval(intervalId);
        intervalId = null;
      }
    };
    const syncClock = () => {
      stopClock();
      if (document.visibilityState === "visible") {
        refreshClock();
        intervalId = window.setInterval(refreshClock, 60_000);
      }
    };

    const handleFocus = () => refreshClock();
    window.addEventListener("focus", handleFocus);
    document.addEventListener("visibilitychange", syncClock);
    syncClock();

    return () => {
      stopClock();
      window.removeEventListener("focus", handleFocus);
      document.removeEventListener("visibilitychange", syncClock);
    };
  }, []);

  const sections = useMemo(
    () => deriveOperatorNoteSections(notes, filter, query, clockNow),
    [clockNow, filter, notes, query]
  );
  const visibleCount = sections.reduce((count, section) => count + section.notes.length, 0);

  function finishEditor() {
    editorDirtyRef.current = false;
    setEditorSaving(false);
    editorSavingRef.current = false;
    const [nextContext, ...remainingContexts] = queuedContextsRef.current;
    if (nextContext) {
      const nextEditor: EditorState = {
        mode: "create",
        context: nextContext,
      };
      editorRef.current = nextEditor;
      setEditorVersion((current) => current + 1);
      setEditor(nextEditor);
      queuedContextsRef.current = remainingContexts;
      setQueuedContexts(remainingContexts);
    } else {
      editorRef.current = null;
      setEditor(null);
    }
  }

  function requestEditorCancel() {
    if (editorSavingRef.current) return;
    if (editorDirtyRef.current) {
      setDiscardAction("editor");
    } else {
      finishEditor();
    }
  }

  async function saveEditor(payload: OperatorNotePayload) {
    if (!editor) return;
    if (editor.mode === "edit") {
      const saved = await notesApi.update(editor.note.id, payload);
      setNotes((current) => current.map((note) => (note.id === saved.id ? saved : note)));
    } else {
      const saved = await notesApi.create(payload);
      setNotes((current) => upsertOperatorNote(current, saved));
      setFilter("open");
    }
    finishEditor();
  }

  async function setCompleted(note: OperatorNote, completed: boolean) {
    if (actionBusyRef.current) return;
    actionBusyRef.current = note.id;
    setActionBusyId(note.id);
    try {
      const saved = await notesApi.setCompleted(note.id, completed);
      setNotes((current) => current.map((item) => (item.id === saved.id ? saved : item)));
      setLoadError(null);
    } catch {
      setLoadError(completed ? "Could not mark the note completed." : "Could not reopen the note.");
    } finally {
      actionBusyRef.current = null;
      setActionBusyId(null);
    }
  }

  async function deleteNote() {
    if (!deleteCandidate || actionBusyRef.current) return;
    const id = deleteCandidate.id;
    actionBusyRef.current = id;
    setActionBusyId(id);
    try {
      await notesApi.delete(id);
      setNotes((current) => current.filter((note) => note.id !== id));
      setDeleteCandidate(null);
      setLoadError(null);
    } catch {
      setLoadError("Could not delete the note.");
    } finally {
      actionBusyRef.current = null;
      setActionBusyId(null);
    }
  }

  async function handlePin() {
    if (pinBusyRef.current) return;
    pinBusyRef.current = true;
    const nextPinned = !pinned;
    setPinBusy(true);
    try {
      await notesApi.setAlwaysOnTop(nextPinned);
      setPinned(nextPinned);
      setWindowError(null);
    } catch {
      setWindowError("Could not change the always-on-top setting.");
    } finally {
      pinBusyRef.current = false;
      setPinBusy(false);
    }
  }

  async function handleMinimize() {
    try {
      await notesApi.minimizeWindow();
    } catch {
      setWindowError("Could not minimize the Notes window.");
    }
  }

  async function confirmDiscard() {
    if (discardAction === "editor") {
      setDiscardAction(null);
      finishEditor();
      return;
    }
    if (discardAction === "window") {
      editorRef.current = null;
      editorSavingRef.current = false;
      editorDirtyRef.current = false;
      queuedContextsRef.current = [];
      setEditor(null);
      setEditorSaving(false);
      setQueuedContexts([]);
      const closed = await handleClose();
      if (!closed) setDiscardAction(null);
    }
  }

  return (
    <div className="h-screen overflow-hidden bg-surface-950 text-white">
      <div className="popup-window-shell flex h-full flex-col overflow-hidden">
        <NotesTitleBar
          pinned={pinned}
          pinBusy={pinBusy}
          helpOpen={helpOpen}
          closeBusy={closeBusy || editorSaving}
          onHelp={() => setHelpOpen(true)}
          onPin={handlePin}
          onMinimize={handleMinimize}
          onClose={requestWindowClose}
        />

        {(windowError || (loadError && notes.length > 0)) && (
          <div
            role="alert"
            className="mx-3 mt-2 flex items-start gap-2 rounded-xl border border-danger-500/30 bg-danger-500/10 px-3 py-2 text-[11px] text-danger-200"
          >
            <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 flex-1">
              {windowError || (notes.length > 0 ? loadError : null)}
            </span>
            <button
              type="button"
              onClick={() => {
                setWindowError(null);
                setLoadError(null);
              }}
              className="rounded p-0.5 text-danger-300 hover:bg-danger-500/15 hover:text-white"
              aria-label="Dismiss error"
            >
              <X className="h-3 w-3" />
            </button>
          </div>
        )}

        {queuedContexts.length > 0 && (
          <div className="mx-3 mt-2 flex items-center gap-2 rounded-xl border border-accent-500/30 bg-accent-500/10 px-3 py-2 text-[11px] text-accent-200">
            <Link2 className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 flex-1">
              {queuedContexts.length} more {queuedContexts.length === 1 ? "call is" : "calls are"}{" "}
              ready for notes after this draft.
            </span>
          </div>
        )}

        <header className="shrink-0 px-3 pb-2 pt-3">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <h1 className="text-base font-semibold tracking-tight">Notes & reminders</h1>
              <p className="mt-0.5 text-[10px] text-surface-500">
                Private notes stored on this device
              </p>
            </div>
            <button
              ref={newNoteButtonRef}
              type="button"
              onClick={() => {
                const nextEditor: EditorState = {
                  mode: "create",
                  context: null,
                };
                editorRef.current = nextEditor;
                editorDirtyRef.current = false;
                setEditorVersion((current) => current + 1);
                setEditor(nextEditor);
              }}
              className="inline-flex h-8 shrink-0 items-center gap-1.5 rounded-xl border border-primary-400/35 bg-primary-500/15 px-3 text-[11px] font-semibold text-primary-200 transition-colors hover:bg-primary-500/25 focus:outline-none focus:ring-2 focus:ring-primary-400/60"
            >
              <Plus className="h-3.5 w-3.5" />
              New note
            </button>
          </div>

          <div className="relative mt-3">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-surface-500" />
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search notes or caller"
              aria-label="Search notes"
              className="h-8 w-full rounded-xl border border-white/10 bg-white/5 pl-8 pr-8 text-xs text-white outline-none placeholder:text-surface-600 focus:border-primary-400/60 focus:ring-1 focus:ring-primary-400/30"
            />
            {query && (
              <button
                type="button"
                onClick={() => setQuery("")}
                className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-surface-500 hover:bg-white/10 hover:text-white"
                aria-label="Clear search"
              >
                <X className="h-3 w-3" />
              </button>
            )}
          </div>

          <OperatorNoteFilterGroup notes={notes} value={filter} onChange={setFilter} />
        </header>

        <main className="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
          {loading ? (
            <div className="flex h-full min-h-52 flex-col items-center justify-center text-surface-500">
              <Loader2 className="mb-3 h-6 w-6 animate-spin text-accent-400" />
              <p className="text-xs">Loading notes…</p>
            </div>
          ) : loadError && notes.length === 0 ? (
            <div
              role="alert"
              className="flex h-full min-h-56 flex-col items-center justify-center px-8 text-center"
            >
              <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-2xl border border-danger-500/25 bg-danger-500/10 text-danger-300">
                <AlertTriangle className="h-5 w-5" />
              </div>
              <h2 className="text-sm font-semibold text-surface-200">Notes could not be loaded</h2>
              <p className="mt-1 max-w-56 text-[10px] leading-relaxed text-surface-500">
                Your saved notes were not changed. Retry when the local service is available.
              </p>
              <button
                type="button"
                onClick={() => {
                  setLoading(true);
                  void loadNotes();
                }}
                className="mt-4 inline-flex h-8 items-center gap-1.5 rounded-xl border border-primary-400/35 bg-primary-500/15 px-3 text-[11px] font-semibold text-primary-200 transition-colors hover:bg-primary-500/25 focus:outline-none focus:ring-2 focus:ring-primary-400/60"
              >
                <RotateCcw className="h-3.5 w-3.5" />
                Retry
              </button>
            </div>
          ) : visibleCount === 0 ? (
            <NotesEmptyState
              hasAnyNotes={notes.length > 0}
              hasQuery={query.trim().length > 0}
              onCreate={() => {
                const nextEditor: EditorState = {
                  mode: "create",
                  context: null,
                };
                editorRef.current = nextEditor;
                editorDirtyRef.current = false;
                setEditorVersion((current) => current + 1);
                setEditor(nextEditor);
              }}
            />
          ) : (
            <div className="space-y-4">
              {sections.map((section) => {
                const Icon = SECTION_ICON[section.kind];
                return (
                  <section key={section.kind} aria-labelledby={`notes-${section.kind}`}>
                    <div className="sticky top-0 z-10 -mx-1 flex items-center gap-1.5 bg-surface-950/90 px-1 py-1.5 backdrop-blur">
                      <Icon
                        className={clsx(
                          "h-3.5 w-3.5",
                          section.kind === "overdue"
                            ? "text-warning-400"
                            : section.kind === "completed"
                              ? "text-success-400"
                              : "text-surface-500"
                        )}
                      />
                      <h2
                        id={`notes-${section.kind}`}
                        className="text-[10px] font-semibold uppercase tracking-[0.12em] text-surface-400"
                      >
                        {section.label}
                      </h2>
                      <span className="text-[9px] tabular-nums text-surface-600">
                        {section.notes.length}
                      </span>
                    </div>
                    <div className="space-y-2">
                      {section.notes.map((note) => (
                        <NoteCard
                          key={note.id}
                          note={note}
                          overdue={section.kind === "overdue"}
                          busy={actionBusyId === note.id}
                          onComplete={(completed) => void setCompleted(note, completed)}
                          onEdit={() => {
                            const nextEditor: EditorState = {
                              mode: "edit",
                              note,
                            };
                            editorRef.current = nextEditor;
                            editorDirtyRef.current = false;
                            setEditorVersion((current) => current + 1);
                            setEditor(nextEditor);
                          }}
                          onDelete={() => setDeleteCandidate(note)}
                        />
                      ))}
                    </div>
                  </section>
                );
              })}
            </div>
          )}
        </main>

        {editor && (
          <NoteEditor
            key={editorVersion}
            editor={editor}
            focusTrapSuspended={discardAction !== null || helpOpen}
            onCancel={requestEditorCancel}
            onDirtyChange={(dirty) => {
              editorDirtyRef.current = dirty;
            }}
            onSavingChange={(saving) => {
              editorSavingRef.current = saving;
              setEditorSaving(saving);
            }}
            onSave={saveEditor}
          />
        )}

        <NotesHelpDialog isOpen={helpOpen} onClose={() => setHelpOpen(false)} />

        <ConfirmDialog
          isOpen={deleteCandidate !== null}
          title="Delete note?"
          message={DELETE_OPERATOR_NOTE_CONFIRMATION}
          confirmLabel={actionBusyId ? "Deleting…" : "Delete"}
          onConfirm={() => void deleteNote()}
          onCancel={() => {
            if (!actionBusyId) setDeleteCandidate(null);
          }}
          type="danger"
          busy={actionBusyId !== null}
          returnFocusRef={newNoteButtonRef}
        />

        <ConfirmDialog
          isOpen={discardAction !== null}
          title={
            discardAction === "window"
              ? queuedContexts.length > 0
                ? "Discard pending notes and close?"
                : "Discard draft and close?"
              : "Discard changes?"
          }
          message={
            discardAction === "window"
              ? queuedContexts.length > 0
                ? `Closing Notes will discard the open draft and ${queuedContexts.length} queued ${
                    queuedContexts.length === 1 ? "call note" : "call notes"
                  }. This cannot be undone.`
                : "Closing Notes will discard the open draft. This cannot be undone."
              : "Your unsaved changes will be lost."
          }
          confirmLabel={closeBusy ? "Closing…" : "Discard"}
          cancelLabel="Keep editing"
          onConfirm={() => void confirmDiscard()}
          onCancel={() => {
            if (!closeBusy) setDiscardAction(null);
          }}
          type="danger"
          busy={closeBusy}
        />
      </div>
    </div>
  );
}

function NotesTitleBar({
  pinned,
  pinBusy,
  helpOpen,
  closeBusy,
  onHelp,
  onPin,
  onMinimize,
  onClose,
}: {
  pinned: boolean;
  pinBusy: boolean;
  helpOpen: boolean;
  closeBusy: boolean;
  onHelp: () => void;
  onPin: () => void;
  onMinimize: () => void;
  onClose: () => void;
}) {
  return (
    <div className="relative flex h-10 shrink-0 items-center border-b border-white/5 bg-surface-950/70 px-2 select-none">
      <div
        className="absolute inset-y-0 left-0 right-[148px]"
        data-tauri-drag-region
        aria-hidden="true"
      />
      <div className="pointer-events-none relative z-10 flex min-w-0 items-center gap-2">
        <div className="flex h-6 w-6 items-center justify-center rounded-lg border border-accent-500/25 bg-accent-500/10 text-accent-300">
          <NotebookPen className="h-3.5 w-3.5" />
        </div>
        <span className="truncate text-[11px] font-medium text-surface-300">Calltrix Notes</span>
      </div>
      <div className="relative z-10 ml-auto flex items-center">
        <button
          type="button"
          onClick={onHelp}
          aria-label="How to use Notes and reminders"
          aria-haspopup="dialog"
          aria-expanded={helpOpen}
          aria-controls="notes-help-dialog"
          title="How to use Notes and reminders"
          className={clsx(
            "flex h-7 w-8 items-center justify-center rounded-lg transition-colors focus:outline-none focus:ring-2 focus:ring-primary-400/60",
            helpOpen
              ? "bg-primary-500/20 text-primary-300"
              : "text-surface-400 hover:bg-white/10 hover:text-white"
          )}
        >
          <CircleHelp className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          onClick={onPin}
          disabled={pinBusy}
          aria-label={pinned ? "Disable always on top" : "Keep Notes window always on top"}
          aria-pressed={pinned}
          title={pinned ? "Always on top enabled" : "Keep always on top"}
          className={clsx(
            "flex h-7 w-8 items-center justify-center rounded-lg transition-colors focus:outline-none focus:ring-2 focus:ring-accent-400/60 disabled:opacity-50",
            pinned
              ? "border border-accent-400/40 bg-accent-500/20 text-accent-300"
              : "text-surface-400 hover:bg-white/10 hover:text-white"
          )}
        >
          {pinBusy ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Pin className={clsx("h-3.5 w-3.5", pinned && "fill-current")} />
          )}
        </button>
        <button
          type="button"
          onClick={onMinimize}
          className="flex h-7 w-8 items-center justify-center rounded-lg text-surface-400 transition-colors hover:bg-white/10 hover:text-white focus:outline-none focus:ring-2 focus:ring-primary-400/60"
          aria-label="Minimize Notes window"
          title="Minimize"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          onClick={onClose}
          disabled={closeBusy}
          className="flex h-7 w-8 items-center justify-center rounded-lg text-surface-400 transition-colors hover:bg-danger-500/70 hover:text-white focus:outline-none focus:ring-2 focus:ring-danger-400/60 disabled:cursor-not-allowed disabled:opacity-50"
          aria-label="Close Notes window"
          title="Close"
        >
          {closeBusy ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <X className="h-3.5 w-3.5" />
          )}
        </button>
      </div>
    </div>
  );
}

function NoteCard({
  note,
  overdue,
  busy,
  onComplete,
  onEdit,
  onDelete,
}: {
  note: OperatorNote;
  overdue: boolean;
  busy: boolean;
  onComplete: (completed: boolean) => void;
  onEdit: () => void;
  onDelete: () => void;
}) {
  const completed = note.completedAt !== null;
  const [expanded, setExpanded] = useState(false);
  const bodyId = useId();
  const preview = getOperatorNotePreview(note.body);
  const subject = note.subjectName?.trim() || note.subjectNumber?.trim() || "";
  const secondarySubject =
    note.subjectName?.trim() && note.subjectNumber?.trim() ? note.subjectNumber.trim() : "";

  return (
    <article
      className={clsx(
        "rounded-2xl border bg-surface-900/72 p-3 shadow-[0_12px_28px_-22px_rgba(0,0,0,0.9)] transition-colors",
        overdue && !completed ? "border-warning-500/30" : "border-white/10 hover:border-white/15",
        completed && "opacity-75"
      )}
    >
      <p
        id={bodyId}
        className={clsx(
          "whitespace-pre-wrap break-words text-[12px] leading-relaxed text-surface-100 select-text",
          completed && "line-through decoration-surface-500"
        )}
      >
        {expanded || !preview.truncated ? note.body : `${preview.text}…`}
      </p>
      {preview.truncated && (
        <button
          type="button"
          onClick={() => setExpanded((current) => !current)}
          aria-expanded={expanded}
          aria-controls={bodyId}
          className="mt-1.5 rounded-md text-[9px] font-medium text-primary-300 transition-colors hover:text-primary-200 focus:outline-none focus:ring-2 focus:ring-primary-400/50"
        >
          {expanded ? "Show less" : "Show more"}
        </button>
      )}

      {(subject || note.dueAtUtc) && (
        <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
          {subject && (
            <span
              className="inline-flex max-w-full items-center gap-1 rounded-full border border-primary-500/20 bg-primary-500/10 px-2 py-1 text-[9px] text-primary-200"
              title={secondarySubject ? `${subject} · ${secondarySubject}` : subject}
            >
              <UserRound className="h-3 w-3 shrink-0" />
              <span className="truncate">{subject}</span>
              {secondarySubject && (
                <span className="truncate text-primary-300/70">· {secondarySubject}</span>
              )}
            </span>
          )}
          {note.dueAtUtc && (
            <span
              className={clsx(
                "inline-flex items-center gap-1 rounded-full border px-2 py-1 text-[9px] tabular-nums",
                overdue && !completed
                  ? "border-warning-500/30 bg-warning-500/10 text-warning-300"
                  : "border-white/10 bg-white/5 text-surface-300"
              )}
            >
              <Bell className="h-3 w-3" />
              {formatReminderTime(note.dueAtUtc)}
            </span>
          )}
        </div>
      )}

      <div className="mt-2.5 flex items-center gap-1 border-t border-white/5 pt-2">
        <button
          type="button"
          onClick={() => onComplete(!completed)}
          disabled={busy}
          className={clsx(
            "inline-flex h-7 items-center gap-1.5 rounded-lg px-2 text-[10px] font-medium transition-colors focus:outline-none focus:ring-2 focus:ring-success-400/50 disabled:opacity-50",
            completed
              ? "text-surface-400 hover:bg-white/10 hover:text-white"
              : "bg-success-500/10 text-success-300 hover:bg-success-500/20"
          )}
        >
          {busy ? (
            <Loader2 className="h-3 w-3 animate-spin" />
          ) : completed ? (
            <RotateCcw className="h-3 w-3" />
          ) : (
            <Check className="h-3 w-3" />
          )}
          {completed ? "Reopen" : "Complete"}
        </button>
        <div className="ml-auto flex items-center gap-0.5">
          <button
            type="button"
            onClick={onEdit}
            disabled={busy}
            className="flex h-7 w-7 items-center justify-center rounded-lg text-surface-500 transition-colors hover:bg-white/10 hover:text-white focus:outline-none focus:ring-2 focus:ring-primary-400/50 disabled:opacity-50"
            aria-label="Edit note"
            title="Edit"
          >
            <Edit3 className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={onDelete}
            disabled={busy}
            className="flex h-7 w-7 items-center justify-center rounded-lg text-surface-500 transition-colors hover:bg-danger-500/15 hover:text-danger-300 focus:outline-none focus:ring-2 focus:ring-danger-400/50 disabled:opacity-50"
            aria-label="Delete note"
            title="Delete"
          >
            <Trash2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </article>
  );
}

function NotesEmptyState({
  hasAnyNotes,
  hasQuery,
  onCreate,
}: {
  hasAnyNotes: boolean;
  hasQuery: boolean;
  onCreate: () => void;
}) {
  return (
    <div className="flex h-full min-h-56 flex-col items-center justify-center px-8 text-center">
      <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-2xl border border-white/10 bg-white/5 text-surface-500">
        {hasQuery ? (
          <Search className="h-5 w-5" />
        ) : hasAnyNotes ? (
          <CheckCircle2 className="h-5 w-5 text-success-400" />
        ) : (
          <FileText className="h-5 w-5" />
        )}
      </div>
      <h2 className="text-sm font-semibold text-surface-200">
        {hasQuery
          ? "No matching notes"
          : hasAnyNotes
            ? "Nothing in this view"
            : "Capture the next follow-up"}
      </h2>
      <p className="mt-1 max-w-56 text-[10px] leading-relaxed text-surface-500">
        {hasQuery
          ? "Try a different word or clear the search."
          : hasAnyNotes
            ? "Change the filter to review your other notes."
            : "Create a note now, with an optional reminder for later."}
      </p>
      {!hasAnyNotes && !hasQuery && (
        <button
          type="button"
          onClick={onCreate}
          className="mt-4 inline-flex h-8 items-center gap-1.5 rounded-xl bg-primary-600 px-3 text-[11px] font-semibold text-white transition-colors hover:bg-primary-500 focus:outline-none focus:ring-2 focus:ring-primary-400/60"
        >
          <Plus className="h-3.5 w-3.5" />
          Create note
        </button>
      )}
    </div>
  );
}

function NoteEditor({
  editor,
  focusTrapSuspended,
  onCancel,
  onDirtyChange,
  onSavingChange,
  onSave,
}: {
  editor: EditorState;
  focusTrapSuspended: boolean;
  onCancel: () => void;
  onDirtyChange: (dirty: boolean) => void;
  onSavingChange: (saving: boolean) => void;
  onSave: (payload: OperatorNotePayload) => Promise<void>;
}) {
  const editingNote = editor.mode === "edit" ? editor.note : null;
  const context =
    editor.mode === "edit" ? noteToContext(editor.note) : (editor.context ?? emptyContext());
  const initialLocal = utcToLocalDateTime(editingNote?.dueAtUtc ?? null);
  const [body, setBody] = useState(editingNote?.body ?? "");
  const [reminderEnabled, setReminderEnabled] = useState(
    editingNote?.dueAtUtc !== null && editingNote?.dueAtUtc !== undefined
  );
  const [dateValue, setDateValue] = useState(initialLocal.date);
  const [timeValue, setTimeValue] = useState(initialLocal.time);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const bodyId = useRef(`operator-note-${Math.random().toString(36).slice(2)}`);
  const dialogRef = useRef<HTMLFormElement | null>(null);
  const bodyRef = useRef<HTMLTextAreaElement | null>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const initialDraftRef = useRef<OperatorNoteDraftSnapshot>({
    body: editingNote?.body ?? "",
    reminderEnabled: editingNote?.dueAtUtc !== null && editingNote?.dueAtUtc !== undefined,
    dateValue: initialLocal.date,
    timeValue: initialLocal.time,
  });

  useEffect(() => {
    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    return () => {
      const previous = previousFocusRef.current;
      if (previous?.isConnected) previous.focus();
    };
  }, []);

  useEffect(() => {
    if (focusTrapSuspended) return undefined;
    const focusFrame = window.requestAnimationFrame(() => bodyRef.current?.focus());
    return () => window.cancelAnimationFrame(focusFrame);
  }, [focusTrapSuspended]);

  useEffect(() => {
    onDirtyChange(
      isOperatorNoteDraftDirty(initialDraftRef.current, {
        body,
        reminderEnabled,
        dateValue,
        timeValue,
      })
    );
  }, [body, dateValue, onDirtyChange, reminderEnabled, timeValue]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (focusTrapSuspended) return;
      if (event.key === "Escape") {
        event.preventDefault();
        if (!saving) onCancel();
        return;
      }
      if (event.key !== "Tab" || !dialogRef.current) return;

      const focusable = Array.from(
        dialogRef.current.querySelectorAll<HTMLElement>(
          [
            "button:not([disabled])",
            "input:not([disabled])",
            "textarea:not([disabled])",
            '[tabindex]:not([tabindex="-1"])',
          ].join(",")
        )
      );
      if (focusable.length === 0) {
        event.preventDefault();
        dialogRef.current.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      } else if (!dialogRef.current.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [focusTrapSuspended, onCancel, saving]);

  function enableReminder(enabled: boolean) {
    setReminderEnabled(enabled);
    setError(null);
    if (enabled && (!dateValue || !timeValue)) {
      const suggested = new Date(Date.now() + 30 * 60 * 1000);
      suggested.setSeconds(0, 0);
      const local = utcToLocalDateTime(suggested.toISOString());
      setDateValue(local.date);
      setTimeValue(local.time);
    }
  }

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (savingRef.current) return;
    const trimmedBody = body.trim();
    if (!trimmedBody) {
      setError("Write a note before saving.");
      return;
    }

    let dueAtUtc: string | null = null;
    if (reminderEnabled) {
      const unchangedExistingTime =
        editingNote?.dueAtUtc && initialLocal.date === dateValue && initialLocal.time === timeValue;
      if (unchangedExistingTime) {
        dueAtUtc = editingNote.dueAtUtc;
      } else {
        const result = localDateTimeToUtc(dateValue, timeValue);
        if (result.error || !result.value) {
          setError(result.error || "Choose a valid reminder time.");
          return;
        }
        dueAtUtc = result.value;
      }
    }

    savingRef.current = true;
    setSaving(true);
    onSavingChange(true);
    setError(null);
    try {
      await onSave({
        body: trimmedBody,
        dueAtUtc,
        contactId: context.contactId ?? null,
        callRecordId: context.callRecordId ?? null,
        accountId: context.accountId ?? null,
        subjectName: context.subjectName?.trim() || null,
        subjectNumber: context.subjectNumber?.trim() || null,
      });
    } catch (saveError) {
      setError(getOperatorNoteSaveError(saveError));
      savingRef.current = false;
      setSaving(false);
      onSavingChange(false);
    }
  }

  const subject = context.subjectName?.trim() || context.subjectNumber?.trim() || "";

  return (
    <div className="fixed inset-0 z-[80] flex items-center justify-center bg-surface-950/75 p-2 backdrop-blur-sm">
      <form
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={`${bodyId.current}-title`}
        aria-busy={saving}
        tabIndex={-1}
        onSubmit={handleSubmit}
        className="max-h-[calc(100vh-1rem)] w-full overflow-y-auto rounded-2xl border border-white/10 bg-surface-900/98 p-4 shadow-[0_28px_70px_-24px_rgba(0,0,0,0.95)] sm:max-w-[390px]"
      >
        <div className="flex items-start justify-between gap-3">
          <div>
            <h2 id={`${bodyId.current}-title`} className="text-sm font-semibold text-white">
              {editingNote ? "Edit note" : "New note"}
            </h2>
            <p className="mt-0.5 text-[10px] text-surface-500">A reminder is optional.</p>
          </div>
          <button
            type="button"
            onClick={onCancel}
            disabled={saving}
            className="flex h-7 w-7 items-center justify-center rounded-lg text-surface-500 hover:bg-white/10 hover:text-white focus:outline-none focus:ring-2 focus:ring-primary-400/50 disabled:opacity-50"
            aria-label="Cancel editing"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>

        {subject && (
          <div className="mt-3 flex items-center gap-2 rounded-xl border border-primary-500/20 bg-primary-500/10 px-3 py-2 text-[10px] text-primary-200">
            <UserRound className="h-3.5 w-3.5 shrink-0" />
            <span className="min-w-0 truncate">
              Linked to {subject}
              {context.subjectName && context.subjectNumber ? ` · ${context.subjectNumber}` : ""}
            </span>
          </div>
        )}

        <label
          htmlFor={bodyId.current}
          className="mt-3 block text-[10px] font-medium text-surface-400"
        >
          Note
        </label>
        <textarea
          ref={bodyRef}
          id={bodyId.current}
          disabled={saving}
          required
          maxLength={4000}
          rows={6}
          value={body}
          onChange={(event) => {
            setBody(event.target.value);
            setError(null);
          }}
          placeholder="What should you remember or follow up on?"
          className="mt-1.5 w-full resize-none rounded-xl border border-white/10 bg-surface-950/60 px-3 py-2.5 text-xs leading-relaxed text-white outline-none placeholder:text-surface-600 focus:border-primary-400/60 focus:ring-1 focus:ring-primary-400/30"
        />
        <div className="mt-1 flex justify-end text-[9px] tabular-nums text-surface-600">
          {body.length}/4000
        </div>

        <label className="mt-2 flex cursor-pointer items-center gap-2.5 rounded-xl border border-white/10 bg-white/[0.03] px-3 py-2.5">
          <input
            type="checkbox"
            disabled={saving}
            checked={reminderEnabled}
            onChange={(event) => enableReminder(event.target.checked)}
            className="h-4 w-4 accent-accent-500"
          />
          <span className="flex min-w-0 flex-1 items-center gap-2">
            <Bell className="h-3.5 w-3.5 text-accent-300" />
            <span>
              <span className="block text-[11px] font-medium text-surface-200">Remind me</span>
              <span className="block text-[9px] text-surface-500">
                Shows when Calltrix is running, or at next launch
              </span>
            </span>
          </span>
        </label>

        {reminderEnabled && (
          <div className="mt-2 grid grid-cols-2 gap-2 rounded-xl border border-accent-500/20 bg-accent-500/5 p-2.5">
            <label className="text-[9px] font-medium text-surface-400">
              Date
              <input
                type="date"
                disabled={saving}
                required
                value={dateValue}
                onChange={(event) => {
                  setDateValue(event.target.value);
                  setError(null);
                }}
                className="mt-1 h-8 w-full rounded-lg border border-white/10 bg-surface-950/70 px-2 text-[10px] text-white outline-none focus:border-accent-400/60"
              />
            </label>
            <label className="text-[9px] font-medium text-surface-400">
              Time
              <input
                type="time"
                disabled={saving}
                required
                value={timeValue}
                onChange={(event) => {
                  setTimeValue(event.target.value);
                  setError(null);
                }}
                className="mt-1 h-8 w-full rounded-lg border border-white/10 bg-surface-950/70 px-2 text-[10px] text-white outline-none focus:border-accent-400/60"
              />
            </label>
            <p className="col-span-2 flex items-center gap-1 text-[9px] text-surface-500">
              <Clock3 className="h-3 w-3" />
              Time zone: {getLocalTimeZoneLabel()}
            </p>
          </div>
        )}

        {error && (
          <p
            role="alert"
            className="mt-2 rounded-lg border border-danger-500/25 bg-danger-500/10 px-2.5 py-2 text-[10px] text-danger-200"
          >
            {error}
          </p>
        )}

        <div className="mt-4 flex justify-end gap-2">
          <button
            type="button"
            onClick={onCancel}
            disabled={saving}
            className="h-8 rounded-xl px-3 text-[10px] font-medium text-surface-400 transition-colors hover:bg-white/10 hover:text-white focus:outline-none focus:ring-2 focus:ring-surface-500/50 disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            type="submit"
            disabled={saving || body.trim().length === 0}
            className="inline-flex h-8 min-w-20 items-center justify-center gap-1.5 rounded-xl bg-primary-600 px-3 text-[10px] font-semibold text-white transition-colors hover:bg-primary-500 focus:outline-none focus:ring-2 focus:ring-primary-400/60 disabled:cursor-not-allowed disabled:opacity-50"
          >
            {saving ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : editingNote ? (
              <Check className="h-3.5 w-3.5" />
            ) : (
              <Plus className="h-3.5 w-3.5" />
            )}
            {saving ? "Saving…" : editingNote ? "Save" : "Create"}
          </button>
        </div>
      </form>
    </div>
  );
}

function noteToContext(note: OperatorNote): OperatorNoteContext {
  return {
    contactId: note.contactId,
    callRecordId: note.callRecordId,
    accountId: note.accountId,
    subjectName: note.subjectName,
    subjectNumber: note.subjectNumber,
  };
}

function emptyContext(): OperatorNoteContext {
  return {
    contactId: null,
    callRecordId: null,
    accountId: null,
    subjectName: null,
    subjectNumber: null,
  };
}

function formatReminderTime(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "Invalid reminder time";
  return date.toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}
