
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { listen, TauriEvent, type UnlistenFn } from "@tauri-apps/api/event";
import type { Window as TauriWindow } from "@tauri-apps/api/window";
import { getIncomingCallIdForPopupLabel } from "./callPopupLabel";
import type {
    Account,
    AccountPayload,
    ActiveCall,
    AnswerAudioPreferences,
    AppSettings,
    AudioDevice,
    CallQualityDiagnostics,
    CallPopupPlacement,
    CallPopupPlacementRequest,
    CallPopupLifecycleStatus,
    PhysicalWindowPosition,
    CallRecord,
    CallStateEvent,
    CompletedCallReport,
    Contact,
    ContactPayload,
    DtmfPayload,
    HangupTrigger,
    ImportContactsResult,
    IncomingCallEvent,
    IncomingCallStatus,
    IncomingRedirectPayload,
    Message,
    MessagePayload,
    MessageThread,
    MyDayQuery,
    MyDayRange,
    MyDaySummary,
    OperatorNote,
    OperatorNoteContext,
    OperatorNoteFilter,
    OperatorNotePayload,
    OperatorNoteSummary,
    RegistrationStatus,
    StartupRecoveryNotice,
    Theme,
    TransferPayload
} from "../types";


export const notificationApi = {
  // The desktop plugin's Notification constructor discards the native promise.
  notify: (title: string, body: string) =>
    invoke<void>("plugin:notification|notify", { options: { title, body } }),
};


export const accountApi = {
  getAll: () => invoke<Account[]>("get_accounts"),

  add: (payload: AccountPayload) =>
    invoke<Account>("add_account", { payload }),

  update: (id: string, payload: AccountPayload) =>
    invoke<void>("update_account", { id, payload }),

  delete: (id: string) => invoke<void>("delete_account", { id }),

  register: (id: string) => invoke<void>("register_account", { id }),

  unregister: (id: string) => invoke<void>("unregister_account", { id }),

  getRegistrationStatus: (id: string) =>
    invoke<RegistrationStatus>("get_registration_status", { id }),
};


export const callApi = {
  make: (number: string, accountId: string, enableVideo = false) =>
    invoke<number>("make_call", { number, accountId, enableVideo }),

  answer: (callId: number, enableVideo = false, source?: "hotkey", audio?: AnswerAudioPreferences) =>
    invoke<void>("answer_call", { callId, enableVideo, ...(source && { source }), ...(audio && { audio }) }),

  hangup: (callId: number, source?: HangupTrigger) =>
    invoke<void>("hangup_call", { callId, ...(source && { source }) }),

  hold: (callId: number, hold: boolean) =>
    invoke<void>("hold_call", { callId, hold }),

  mute: (callId: number, muted: boolean) =>
    invoke<void>("mute_call", { callId, muted }),

  setSpeakerMuted: (callId: number, muted: boolean) =>
    invoke<void>("set_call_output_muted", { callId, muted }),

  transfer: (payload: TransferPayload) =>
    invoke<void>("transfer_call", { payload }),

  redirectIncoming: (payload: IncomingRedirectPayload) =>
    invoke<void>("redirect_incoming_call", { payload }),

  sendDtmf: (payload: DtmfPayload) =>
    invoke<void>("send_dtmf", { payload }),

  getHistory: (limit?: number) =>
    invoke<CallRecord[]>("get_call_history", { limit }),

  getCompletedCallReport: (id: string) =>
    invoke<CompletedCallReport | null>("get_completed_call_report", { id }),

  exportCompletedCallReport: (id: string) =>
    invoke<string>("export_completed_call_report", { id }),

  clearHistory: () =>
    invoke<void>("clear_call_history"),

  deleteRecord: (id: string) =>
    invoke<void>("delete_call_record", { id }),

  getActiveCalls: () =>
    invoke<ActiveCall[]>("get_active_calls"),

  getIncomingCallDetails: (callId: number) =>
    invoke<IncomingCallEvent>("get_incoming_call_details", { callId }),

  getIncomingCallStatus: (callId: number) =>
    invoke<IncomingCallStatus | null>("get_incoming_call_status", { callId }),

  getQualityDiagnostics: () =>
    invoke<CallQualityDiagnostics[]>("get_call_quality_diagnostics"),

  stopRecording: (callId: number) =>
    invoke<void>("stop_recording", { callId }),

  pollEvents: () =>
    invoke<CallStateEvent[]>("poll_call_events"),

  toggleVideo: (callId: number, enable: boolean) =>
    invoke<void>("toggle_video_call", { callId, enable }),

  getMicLevel: () => invoke<number>("get_mic_level"),
  getSpeakerLevel: () => invoke<number>("get_speaker_level"),
  startMicMonitor: () => invoke<void>("start_mic_monitor"),
  stopMicMonitor: () => invoke<void>("stop_mic_monitor"),
  startMicLoopback: () => invoke<void>("start_mic_loopback"),
  stopMicLoopback: () => invoke<void>("stop_mic_loopback"),
};


export const contactApi = {
  getAll: () => invoke<Contact[]>("get_contacts"),

  add: (payload: ContactPayload) =>
    invoke<Contact>("add_contact", { payload }),

  update: (id: string, payload: ContactPayload) =>
    invoke<void>("update_contact", { id, payload }),

  delete: (id: string) => invoke<void>("delete_contact", { id }),

  search: (query: string) =>
    invoke<Contact[]>("search_contacts", { query }),
};


let settingsOperationQueue: Promise<void> = Promise.resolve();

function enqueueSettingsOperation<T>(operation: () => Promise<T>): Promise<T> {
  const result = settingsOperationQueue.then(operation, operation);
  settingsOperationQueue = result.then(
    () => undefined,
    () => undefined,
  );
  return result;
}

function getSettings(): Promise<AppSettings> {
  return enqueueSettingsOperation(() => invoke<AppSettings>("get_settings"));
}

function updateSettings(settings: AppSettings): Promise<AppSettings> {
  return enqueueSettingsOperation(() =>
    invoke<AppSettings>("update_settings", { settings }),
  );
}

function patchSettings(patch: Partial<AppSettings>): Promise<AppSettings> {
  return enqueueSettingsOperation(() =>
    invoke<AppSettings>("patch_settings", { patch }),
  );
}

export const settingsApi = {
  get: getSettings,

  getAnswerHotkey: () => invoke<string>("get_answer_hotkey"),

  getStartupRecoveryNotices: () =>
    invoke<StartupRecoveryNotice[]>("get_startup_recovery_notices"),

  update: updateSettings,
  patch: patchSettings,

  getAudioDevices: () => invoke<AudioDevice[]>("get_audio_devices"),
};

export const diagnosticsApi = {
  getLogDirectory: () =>
    invoke<string>("get_log_directory"),

  openLogDirectory: () =>
    invoke<void>("open_log_directory"),

  exportBundle: () =>
    invoke<string>("export_diagnostics_bundle"),
};


// Tauri 2.12.5 serializes WebviewRef.window_label in Rust but the JS helper
// reads windowLabel. Validate the parent before creating a window-scoped handle.
type WebviewRef = { label: string; window_label?: string; windowLabel?: string };

async function getIncomingPopupWindows(): Promise<Pick<TauriWindow, "label" | "close" | "onMoved">[]> {
  const views = await invoke<WebviewRef[]>("plugin:webview|get_all_webviews");
  return views.filter(({ label, window_label, windowLabel }) => {
    if (typeof label !== "string" || getIncomingCallIdForPopupLabel(label) === null) return false;
    const parent = window_label ?? windowLabel;
    if (!parent || (window_label !== undefined && windowLabel !== undefined && window_label !== windowLabel)) {
      throw new Error("Invalid incoming window identity");
    }
    return parent === label;
  }).map(({ label }) => ({
    label,
    close: () => invoke<void>("plugin:window|close", { label }),
    onMoved: handler => listen<PhysicalWindowPosition>(
      TauriEvent.WINDOW_MOVED,
      event => handler({ ...event, payload: new PhysicalPosition(event.payload.x, event.payload.y) }),
      { target: { kind: "Window", label } },
    ),
  }));
}

export const windowApi = {
  getIncomingPopupWindows,
  reportCallPopupLifecycle: (status: CallPopupLifecycleStatus) =>
    invoke<void>("report_call_popup_lifecycle", { status }),

  placeCallPopup: (request: CallPopupPlacementRequest) =>
    invoke<CallPopupPlacement>("place_call_popup", { request }),

  restoreMainWindowPosition: (position: PhysicalWindowPosition | null) =>
    invoke<void>("restore_main_window_position", { position }),

  unminimize: async () => getCurrentWebviewWindow().unminimize(),

  toggleAlwaysOnTop: () => invoke<boolean>("toggle_always_on_top"),

  minimize: () => invoke<void>("window_minimize"),

  maximize: () => invoke<void>("window_maximize"),

  close: () => invoke<void>("window_close"),
};

export const myDayApi = {
  getSummary: (range: MyDayRange, accountId: string | null) => {
    const query: MyDayQuery = { range, accountId };
    return invoke<MyDaySummary>("get_my_day", { query });
  },
};

export const notesApi = {
  list: (filter: OperatorNoteFilter = "all") =>
    invoke<OperatorNote[]>("list_operator_notes", { filter }),

  create: (payload: OperatorNotePayload) =>
    invoke<OperatorNote>("create_operator_note", { payload }),

  update: (id: string, payload: OperatorNotePayload) =>
    invoke<OperatorNote>("update_operator_note", { id, payload }),

  setCompleted: (id: string, completed: boolean) =>
    invoke<OperatorNote>("set_operator_note_completed", { id, completed }),

  delete: (id: string) =>
    invoke<void>("delete_operator_note", { id }),

  getSummary: () =>
    invoke<OperatorNoteSummary>("get_operator_note_summary"),

  getTheme: () =>
    invoke<Theme>("get_notes_theme"),

  openWindow: (context?: OperatorNoteContext | null) =>
    invoke<void>("open_notes_window", { context: context ?? null }),

  getWindowOpen: () =>
    invoke<boolean>("get_notes_window_open"),

  toggleWindow: () =>
    invoke<void>("toggle_notes_window"),

  takePendingContext: () =>
    invoke<OperatorNoteContext | null>("take_pending_operator_note_context"),

  setAlwaysOnTop: (enabled: boolean) =>
    invoke<void>("set_notes_window_always_on_top", { enabled }),

  minimizeWindow: () =>
    invoke<void>("notes_window_minimize"),

  closeWindow: () =>
    invoke<void>("notes_window_close"),

  onCloseRequested: async (
    handler: () => void | Promise<void>,
  ): Promise<UnlistenFn> =>
    getCurrentWebviewWindow().listen(
      TauriEvent.WINDOW_CLOSE_REQUESTED,
      handler,
    ),
};


export const messageApi = {
  send: (payload: MessagePayload) =>
    invoke<string>("send_message", { payload }),

  getMessages: (threadId: string, limit?: number) =>
    invoke<Message[]>("get_messages", { threadId, limit }),

  getThreads: () =>
    invoke<MessageThread[]>("get_message_threads"),

  deleteThread: (threadId: string) =>
    invoke<void>("delete_message_thread", { threadId }),

  markRead: (threadId: string) =>
    invoke<void>("mark_messages_read", { threadId }),

  retry: (messageId: string, remoteNumber: string, content: string, accountId: string) =>
    invoke<string>("retry_message", { messageId, remoteNumber, content, accountId }),
};


export const presenceApi = {
  subscribe: (number: string, accountId: string) =>
    invoke<void>("subscribe_presence", { number, accountId }),
};


export const conferenceApi = {
  create: () =>
    invoke<string>("create_conference"),

  addCall: (confId: string, callId: number) =>
    invoke<void>("add_to_conference", { confId, callId }),

  removeCall: (confId: string, callId: number) =>
    invoke<void>("remove_from_conference", { confId, callId }),
};


export const dataApi = {
  exportContacts: (path: string) =>
    invoke<number>("export_contacts", { path }),

  importContacts: (path: string) =>
    invoke<ImportContactsResult>("import_contacts", { path }),

  exportCallHistory: (path: string) =>
    invoke<number>("export_call_history", { path }),
};
