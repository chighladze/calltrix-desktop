import { listen } from "@tauri-apps/api/event";
import { clsx } from "clsx";
import {
  BarChart3,
  Clock,
  MessageCircle,
  Minus,
  NotebookPen,
  Phone,
  Settings,
  Square,
  Users,
  X,
} from "lucide-react";
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router-dom";
import { OutgoingCallStatus } from "../components/OutgoingCallStatus";
import { IncomingCallsRegion } from "../components/IncomingCallsRegion";
import { RegistrationStatusButton } from "../components/RegistrationStatusButton";
import { connectionPreset, type SipConnectionPreset } from "../utils/productCapabilities";
import { AppNotificationRegion } from "../components/StartupRecoveryBanner";
import { useAnswerHotkey } from "../hooks/useAnswerHotkey";
import { useIncomingCallActionUpdates } from "../hooks/useIncomingCallActionUpdates";
import { useSipEvents } from "../hooks/useSipEvents";
import { InlineIncomingCall } from "../pages/IncomingCallWindow";
import { useOperatorNoteSummary } from "../hooks/useOperatorNoteSummary";
import { useAccountStore } from "../store/accountStore";
import { useAccountEditorGuardStore } from "../store/accountEditorGuardStore";
import { useAppStore } from "../store/appStore";
import type { RegistrationStatus } from "../types";
import { messageApi, notesApi, settingsApi, windowApi } from "../utils/api";
import { loadInitialAccounts, loadInitialSettings } from "../utils/initialHydration";
import { getNotesButtonCopy } from "../utils/notesButtonCopy";
import { NOTES_WINDOW_STATE_CHANGED_EVENT } from "../utils/notesWindowEvents";
import {
  getRegistrationStatusAction,
  registrationActionError,
  toggleRegistrationStatus,
  type RegistrationStatusAction,
} from "../utils/registrationStatusToggle";
import { friendlyRegistrationMessage } from "../utils/sipRegistration";
import { isPrimaryTitleBarDoubleClick } from "../utils/titleBarDoubleClick";
import { appNotificationReducer, createAppNotificationState, getPendingIncomingAction } from "../utils/appNotifications";
import { subscribeLocalRuntimeErrors } from "../utils/runtimeErrors";

const allTabs = [
  { path: "/", icon: Phone, label: "Dialer" },
  { path: "/contacts", icon: Users, label: "Contacts" },
  { path: "/messages", icon: MessageCircle, label: "Messages" },
  { path: "/history", icon: Clock, label: "History" },
  { path: "/my-day", icon: BarChart3, label: "My Day" },
] as const;

function getReminderStatusAnnouncement(
  dueCount: number,
  loading: boolean,
  unavailable: boolean
): string {
  if (unavailable) {
    return dueCount > 0
      ? `Reminder status unavailable. Last known: ${dueCount} due ${
          dueCount === 1 ? "reminder" : "reminders"
        }.`
      : "Reminder status unavailable.";
  }
  if (loading) return "";
  if (dueCount === 0) return "No due reminders.";
  return `${dueCount} due ${dueCount === 1 ? "reminder" : "reminders"}.`;
}

export function AppLayout() {
  // Subscribe to SIP events from backend
  const inlineCalls = useSipEvents();

  const {
    accounts,
    selectedAccountId,
    switchingAccountIds,
    registrationStatuses,
    unregisterFailureMessages,
    pendingRegistrationActions,
    runRegistrationCommand,
    updateRegistrationStatus,
  } = useAccountStore();
  const { checkVideoAvailable } = useAppStore();
  const [unreadMessages, setUnreadMessages] = useState(0);
  const [notifications, dispatchNotification] = useReducer(appNotificationReducer, undefined, createAppNotificationState);
  const notesRequestSequenceRef = useRef(0);
  const mainContentRef = useRef<HTMLElement | null>(null);
  const [notesWindowOpen, setNotesWindowOpen] = useState(false);
  const [notesWindowBusy, setNotesWindowBusy] = useState(false);
  const [connectActionError, setConnectActionError] = useState<{
    accountId: string;
    message: string;
  } | null>(null);
  const statusToggleInFlightRef = useRef(false);
  const notesWindowOpenRef = useRef(false);
  const notesWindowBusyRef = useRef(false);
  const notesWindowEventVersionRef = useRef(0);
  const {
    summary: noteSummary,
    loading: noteSummaryLoading,
    error: noteSummaryError,
  } = useOperatorNoteSummary();
  const location = useLocation();
  const navigate = useNavigate();
  const tabs = allTabs;

  useIncomingCallActionUpdates((update) => {
    dispatchNotification({ type: "incoming", update });
  });
  useEffect(() => subscribeLocalRuntimeErrors(({ runtime }) => {
    dispatchNotification({ type: "runtime-error", runtime });
  }), []);
  useAnswerHotkey();

  const applyNotesWindowState = useCallback((isOpen: boolean) => {
    notesWindowOpenRef.current = isOpen;
    setNotesWindowOpen(isOpen);
  }, []);

  // Load unread message count
  const refreshUnread = async () => {
    try {
      const threads = await messageApi.getThreads();
      const total = threads.reduce((sum, t) => sum + t.unreadCount, 0);
      setUnreadMessages(total);
    } catch {
      // ignore
    }
  };

  // Load settings on mount
  useEffect(() => {
    let disposed = false;
    void loadInitialSettings(() => !disposed)
      .catch(() => console.error("Failed to load settings."));
    settingsApi
      .getStartupRecoveryNotices()
      .then(notices => { if (!disposed) dispatchNotification({ type: "startup-loaded", notices }); })
      .catch(() => console.error("Failed to load startup recovery notices."));
    checkVideoAvailable();
    return () => { disposed = true; };
  }, [checkVideoAvailable]);

  // Load accounts on mount (registration status comes via events from useSipEvents)
  useEffect(() => {
    let disposed = false;
    void loadInitialAccounts(() => !disposed)
      .catch(() => console.error("Failed to load accounts."));
    return () => { disposed = true; };
  }, []);

  // Load unread count on mount and update on incoming messages
  useEffect(() => {
    refreshUnread();
    // Listen for new incoming messages to update badge
    let unlisten: (() => void) | null = null;
    listen("sip-incoming-message", () => {
      refreshUnread();
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(console.error);
    return () => {
      unlisten?.();
    };
  }, []);

  // Reset unread count when user navigates to Messages tab
  useEffect(() => {
    if (location.pathname === "/messages") {
      setUnreadMessages(0);
    }
  }, [location.pathname]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    let eventVersionBeforeQuery: number | null = null;
    const token = ++notesRequestSequenceRef.current;
    dispatchNotification({ type: "notes-start", token });

    const subscribe = async () => {
      const registeredUnlisten = await listen<boolean>(
        NOTES_WINDOW_STATE_CHANGED_EVENT,
        (event) => {
          if (!disposed) {
            notesWindowEventVersionRef.current += 1;
            applyNotesWindowState(event.payload);
            dispatchNotification({ type: "notes-resolved", token: notesRequestSequenceRef.current });
          }
        }
      );
      if (disposed) {
        registeredUnlisten();
        return;
      }
      unlisten = registeredUnlisten;
      eventVersionBeforeQuery = notesWindowEventVersionRef.current;
      const isOpen = await notesApi.getWindowOpen();
      if (!disposed && token === notesRequestSequenceRef.current && notesWindowEventVersionRef.current === eventVersionBeforeQuery) {
        applyNotesWindowState(isOpen);
        dispatchNotification({ type: "notes-resolved", token });
      }
    };

    void subscribe().catch(() => {
      if (
        !disposed &&
        (eventVersionBeforeQuery === null ||
          notesWindowEventVersionRef.current === eventVersionBeforeQuery)
      ) {
        dispatchNotification({ type: "notes-error", token, message: "Could not read the Notes window state." });
      }
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [applyNotesWindowState]);

  // Toggle online/offline for selected account
  async function toggleOnlineStatus() {
    const accountId = selectedAccountId;
    if (!accountId || statusToggleInFlightRef.current || useAccountStore.getState().switchingAccountIds.length > 0) return;

    const status = useAccountStore.getState().getStatus(accountId);
    const action = getRegistrationStatusAction(status);
    if (!action) return;

    setConnectActionError((current) => (current?.accountId === accountId ? null : current));

    try {
      await runRegistrationCommand(accountId, action, () => toggleRegistrationStatus({
        accountId,
        status,
        inFlight: statusToggleInFlightRef,
        updateRegistrationStatus: (id, next) => {
          if (typeof next !== "object" || useAccountStore.getState().getStatus(id) === "registering") {
            updateRegistrationStatus(id, next);
          }
        },
        shouldRemainOnline: (requestedAccountId) =>
          useAccountStore.getState().selectedAccountId === requestedAccountId,
      }));
    } catch (error) {
      if (action === "go-online") {
        setConnectActionError({ accountId, message: registrationActionError(action, error) });
      }
      console.error("Failed to update SIP registration status.");
    }
  }

  // Registration status for the selected account
  const currentStatus = selectedAccountId
    ? registrationStatuses[selectedAccountId]
    : "unregistered";
  const rawErrorMessage =
    typeof currentStatus === "object" && currentStatus !== null && "error" in currentStatus
      ? currentStatus.error.message
      : null;
  const disconnectFailure = selectedAccountId ? unregisterFailureMessages.get(selectedAccountId) : undefined;
  const errorMessage = currentStatus === "unregisterFailed" ? disconnectFailure ?? null : friendlyRegistrationMessage(rawErrorMessage);
  const selectedAccount = accounts.find((account) => account.id === selectedAccountId);
  const canToggleStatus = Boolean(selectedAccount?.enabled);
  const noteSummaryUnavailable = noteSummaryError !== null;

  async function toggleNotesWindow() {
    if (notesWindowBusyRef.current) return;
    const wasOpen = notesWindowOpenRef.current;
    const token = ++notesRequestSequenceRef.current;
    const eventVersion = notesWindowEventVersionRef.current;
    dispatchNotification({ type: "notes-start", token });
    notesWindowBusyRef.current = true;
    setNotesWindowBusy(true);
    try {
      await notesApi.toggleWindow();
      if (!wasOpen) {
        const isOpen = await notesApi.getWindowOpen();
        if (token === notesRequestSequenceRef.current && eventVersion === notesWindowEventVersionRef.current) applyNotesWindowState(isOpen);
      }
      dispatchNotification({ type: "notes-resolved", token });
    } catch {
      dispatchNotification({ type: "notes-error", token, message: wasOpen
        ? "Could not close Notes. Please try again."
        : "Could not open Notes. Please try again." });
    } finally {
      notesWindowBusyRef.current = false;
      setNotesWindowBusy(false);
    }
  }

  return (
    <div className="flex flex-col h-screen text-white bg-transparent">
      <TitleBar
        registrationStatus={currentStatus}
        preset={selectedAccount && connectionPreset(selectedAccount)}
        errorMessage={errorMessage}
        operationError={
          disconnectFailure ?? (connectActionError?.accountId === selectedAccountId ? connectActionError.message : null)
        }
        pendingStatusAction={selectedAccountId ? pendingRegistrationActions.get(selectedAccountId) ?? null : null}
        statusChangeBlocked={
          switchingAccountIds.length > 0 || [...pendingRegistrationActions.keys()].some(id => id !== selectedAccountId)
        }
        canToggleStatus={canToggleStatus}
        onToggleStatus={toggleOnlineStatus}
        dueNoteCount={noteSummary.dueCount}
        noteSummaryLoading={noteSummaryLoading}
        noteSummaryError={noteSummaryUnavailable}
        notesWindowOpen={notesWindowOpen}
        notesWindowBusy={notesWindowBusy}
        onToggleNotes={() => void toggleNotesWindow()}
      />

      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {getReminderStatusAnnouncement(
          noteSummary.dueCount,
          noteSummaryLoading,
          noteSummaryUnavailable
        )}
      </span>

      <AppNotificationRegion
        notifications={notifications.items}
        onDismiss={id => dispatchNotification({ type: "dismiss", id })}
        onEmptyFocus={() => mainContentRef.current?.focus()}
      />

      {inlineCalls.length > 0 && (
        <IncomingCallsRegion>
          {inlineCalls.map(call => (
            <InlineIncomingCall key={call.callId} call={call}
              existingAction={getPendingIncomingAction(notifications, call.callId)} />
          ))}
        </IncomingCallsRegion>
      )}
      <OutgoingCallStatus showActiveCall={location.pathname !== "/"} onReturnToCall={() => navigate("/")} />

      <main ref={mainContentRef} tabIndex={-1} aria-label="Application content" className="flex-1 flex flex-col relative z-0 overflow-hidden outline-none">
        <div key={location.pathname} className="flex-1 min-h-0">
          <Outlet />
        </div>
      </main>

      {/* Bottom Navigation */}
      <div className="shrink-0 w-full relative z-40">
        {/* Ambient glow effect */}
        <div className="absolute inset-x-0 -top-8 h-16 bg-gradient-to-t from-primary-500/5 to-transparent pointer-events-none" />
        <div className="absolute inset-0 bg-surface-950/70 backdrop-blur-2xl border-t border-white/10 shadow-[0_-8px_32px_-8px_rgba(0,0,0,0.6)]" />
        <BottomNav unreadMessages={unreadMessages} tabs={tabs} />
      </div>
    </div>
  );
}

function TitleBar({
  preset,
  registrationStatus,
  errorMessage,
  operationError,
  pendingStatusAction,
  statusChangeBlocked,
  canToggleStatus,
  onToggleStatus,
  dueNoteCount,
  noteSummaryLoading,
  noteSummaryError,
  notesWindowOpen,
  notesWindowBusy,
  onToggleNotes,
}: {
  registrationStatus: RegistrationStatus;
  preset?: SipConnectionPreset;
  errorMessage: string | null;
  operationError: string | null;
  pendingStatusAction: RegistrationStatusAction | null;
  statusChangeBlocked: boolean;
  canToggleStatus: boolean;
  onToggleStatus: () => void;
  dueNoteCount: number;
  noteSummaryLoading: boolean;
  noteSummaryError: boolean;
  notesWindowOpen: boolean;
  notesWindowBusy: boolean;
  onToggleNotes: () => void;
}) {
  const leftControlsRef = useRef<HTMLDivElement | null>(null);
  const rightControlsRef = useRef<HTMLDivElement | null>(null);
  const [dragRegionInsets, setDragRegionInsets] = useState({ left: 188, right: 144 });
  const navigate = useNavigate();
  const { dirty: accountEditorDirty, saving: accountEditorSaving } = useAccountEditorGuardStore();

  useEffect(() => {
    const measureDragRegion = () => {
      const leftWidth = leftControlsRef.current?.getBoundingClientRect().width ?? 0;
      const rightWidth = rightControlsRef.current?.getBoundingClientRect().width ?? 0;
      const nextInsets = {
        left: Math.ceil(leftWidth + 8),
        right: Math.ceil(rightWidth + 8),
      };

      setDragRegionInsets((current) =>
        current.left === nextInsets.left && current.right === nextInsets.right
          ? current
          : nextInsets
      );
    };

    measureDragRegion();
    window.addEventListener("resize", measureDragRegion);

    if (typeof ResizeObserver === "undefined") {
      return () => window.removeEventListener("resize", measureDragRegion);
    }

    const observer = new ResizeObserver(measureDragRegion);
    if (leftControlsRef.current) observer.observe(leftControlsRef.current);
    if (rightControlsRef.current) observer.observe(rightControlsRef.current);

    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measureDragRegion);
    };
  }, []);

  const notesButtonCopy = getNotesButtonCopy(
    dueNoteCount,
    noteSummaryLoading,
    noteSummaryError,
    notesWindowOpen
  );

  async function handleMinimize() {
    try {
      await windowApi.minimize();
    } catch (err) {
      console.error("Failed to minimize:", err);
    }
  }

  async function handleMaximize() {
    try {
      await windowApi.maximize();
    } catch (err) {
      console.error("Failed to maximize:", err);
    }
  }

  async function handleClose() {
    if (accountEditorSaving) return;
    if (
      accountEditorDirty &&
      !window.confirm("Discard unsaved SIP account changes and close Calltrix?")
    ) {
      return;
    }
    try {
      await windowApi.close();
    } catch (err) {
      console.error("Failed to close:", err);
    }
  }

  return (
    <div className="app-titlebar flex items-center justify-between h-9 px-3 bg-surface-950/40 backdrop-blur-md border-b border-white/5 select-none relative z-50">
      <div
        aria-hidden="true"
        data-tauri-drag-region
        onDoubleClick={(event) => {
          if (isPrimaryTitleBarDoubleClick(event)) {
            void handleMaximize();
          }
        }}
        className="absolute inset-y-0 z-0"
        style={{ left: `${dragRegionInsets.left}px`, right: `${dragRegionInsets.right}px` }}
      />

      <div ref={leftControlsRef} className="relative z-10 flex shrink-0 items-center gap-1">
        <img
          src="/logo.png"
          alt="Calltrix"
          className="-ml-1 h-7 w-7 pointer-events-none"
          draggable={false}
          onError={(e) => {
            (e.target as HTMLImageElement).style.display = "none";
          }}
        />

        <RegistrationStatusButton
          preset={preset}
          status={registrationStatus}
          canToggle={canToggleStatus}
          pendingAction={pendingStatusAction}
          blockedByOtherAccount={statusChangeBlocked}
          errorMessage={errorMessage}
          operationError={operationError}
          onToggle={onToggleStatus}
        />
      </div>

      <div className="h-full min-w-4 flex-1 pointer-events-none" aria-hidden="true" />

      <div ref={rightControlsRef} className="relative z-10 flex shrink-0 items-center">
        <button
          type="button"
          onClick={onToggleNotes}
          disabled={notesWindowBusy}
          className={clsx(
            "relative mr-0.5 rounded border p-1.5 transition-colors focus:outline-none focus:ring-2 focus:ring-primary-400/50 disabled:cursor-wait disabled:opacity-70",
            notesWindowOpen
              ? "border-primary-400/35 bg-primary-500/20 text-primary-300 shadow-[0_0_10px_rgba(59,130,246,0.22)] hover:bg-primary-500/30 hover:text-primary-200"
              : "border-transparent text-surface-400 hover:bg-surface-700 hover:text-white"
          )}
          title={notesButtonCopy.title}
          aria-label={notesButtonCopy.ariaLabel}
          aria-pressed={notesWindowOpen}
          aria-busy={notesWindowBusy}
        >
          <NotebookPen size={12} />
          {dueNoteCount > 0 && (
            <span
              className={clsx(
                "absolute -right-0.5 -top-0.5 flex h-3.5 min-w-3.5 items-center justify-center rounded-full border border-surface-950 bg-warning-400 px-0.5 text-[7px] font-bold leading-none text-surface-950 shadow-[0_0_8px_rgba(250,204,21,0.55)]",
                dueNoteCount > 9 && "min-w-4"
              )}
              aria-hidden="true"
            >
              {dueNoteCount > 99 ? "99+" : dueNoteCount}
            </span>
          )}
          {noteSummaryLoading && dueNoteCount === 0 && (
            <span
              className="absolute right-0 top-0 h-1.5 w-1.5 animate-pulse rounded-full bg-surface-500"
              aria-hidden="true"
            />
          )}
          {noteSummaryError && (
            <span
              className="absolute -bottom-0.5 -right-0.5 h-1.5 w-1.5 rounded-full border border-surface-950 bg-danger-400"
              aria-hidden="true"
            />
          )}
        </button>
        <button
          onClick={() => {
            if (accountEditorSaving) return;
            if (accountEditorDirty && !window.confirm("Discard unsaved SIP account changes?")) {
              return;
            }
            navigate("/settings");
          }}
          disabled={accountEditorSaving}
          className="p-1.5 text-surface-400 hover:text-white hover:bg-surface-700 rounded transition-colors mr-1 disabled:cursor-wait disabled:opacity-50"
          title="Settings"
        >
          <Settings size={12} />
        </button>
        <button
          onClick={handleMinimize}
          className="p-1.5 text-surface-400 hover:text-white hover:bg-surface-700 rounded transition-colors"
          title="Minimize"
        >
          <Minus size={12} />
        </button>
        <button
          onClick={handleMaximize}
          className="p-1.5 text-surface-400 hover:text-white hover:bg-surface-700 rounded transition-colors"
          title="Maximize"
        >
          <Square size={10} />
        </button>
        <button
          onClick={handleClose}
          disabled={accountEditorSaving}
          className="p-1.5 text-surface-400 hover:text-white hover:bg-danger-600 rounded transition-colors disabled:cursor-wait disabled:opacity-50"
          title="Close"
        >
          <X size={12} />
        </button>
      </div>
    </div>
  );
}

function BottomNav({
  unreadMessages,
  tabs,
}: {
  unreadMessages?: number;
  tabs: ReadonlyArray<{ path: string; icon: typeof Phone; label: string }>;
}) {
  const location = useLocation();
  const navigate = useNavigate();
  const { dirty: accountEditorDirty, saving: accountEditorSaving } = useAccountEditorGuardStore();
  const activeIndex = tabs.findIndex((t) => t.path === location.pathname);
  const lastActiveIndexRef = useRef(0);

  useEffect(() => {
    if (activeIndex >= 0) {
      lastActiveIndexRef.current = activeIndex;
    }
  }, [activeIndex]);

  const indicatorIndex = activeIndex >= 0 ? activeIndex : lastActiveIndexRef.current;

  return (
    <nav className="relative flex items-center h-16 px-3 gap-2 pb-safe overflow-hidden">
      {/* Sliding Active Indicator with glassmorphism */}
      <div
        className={clsx(
          "absolute top-2 bottom-2 rounded-2xl transition-all duration-500 ease-[cubic-bezier(0.34,1.56,0.64,1)]",
          "bg-gradient-to-b from-white/10 to-white/5 border border-white/15",
          "shadow-[0_4px_24px_-4px_rgba(59,130,246,0.25),inset_0_1px_0_rgba(255,255,255,0.1)]",
          "backdrop-blur-sm",
          activeIndex === -1 ? "opacity-0 scale-95" : "opacity-100 scale-100"
        )}
        style={{
          width: `calc((100% - 24px - ${(tabs.length - 1) * 8}px) / ${tabs.length})`,
          left: `calc(12px + (${indicatorIndex} * ((100% - 24px - ${(tabs.length - 1) * 8}px) / ${tabs.length} + 8px)))`,
        }}
      />

      {tabs.map(({ path, icon: Icon, label }) => {
        const isActive = location.pathname === path;
        const showBadge = path === "/messages" && unreadMessages != null && unreadMessages > 0;
        return (
          <button
            key={path}
            onClick={() => {
              if (accountEditorSaving) return;
              if (accountEditorDirty && !window.confirm("Discard unsaved SIP account changes?")) {
                return;
              }
              navigate(path);
            }}
            disabled={accountEditorSaving}
            title={label}
            aria-label={label}
            aria-current={isActive ? "page" : undefined}
            className={clsx(
              "relative z-10 flex-1 flex flex-col items-center justify-center h-12 rounded-xl transition-all duration-300 focus-visible:ring-2 focus-visible:ring-primary-400",
              isActive ? "text-white" : "text-surface-400 hover:text-surface-200 hover:bg-white/5",
              accountEditorSaving && "cursor-wait opacity-50"
            )}
          >
            <div
              className={clsx(
                "transition-transform duration-300 ease-[cubic-bezier(0.22,1,0.36,1)] transform-gpu origin-center",
                isActive ? "scale-[1.30]" : "scale-100"
              )}
            >
              <Icon
                className={clsx(
                  "w-5 h-5 transition-colors duration-300",
                  isActive ? "drop-shadow-[0_0_10px_rgba(147,197,253,0.8)]" : ""
                )}
                strokeWidth={isActive ? 2.5 : 1.5}
              />
            </div>

            {showBadge && (
              <span className="absolute top-0.5 right-1/4 min-w-[18px] h-[18px] bg-gradient-to-b from-danger-400 to-danger-600 text-white text-[9px] font-bold rounded-full flex items-center justify-center px-1.5 border-2 border-surface-950 shadow-[0_2px_8px_rgba(239,68,68,0.5)] animate-pulse">
                {unreadMessages > 99 ? "99+" : unreadMessages}
              </span>
            )}
          </button>
        );
      })}
    </nav>
  );
}
