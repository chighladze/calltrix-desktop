export type Transport = "udp" | "tcp" | "udpTcp" | "tls";
export type SrtpMode = "disabled" | "optional" | "required";
export type RegistrationStatus =
  | "unregistered"
  | "unregistering"
  | "unregisterFailed"
  | "registering"
  | "registered"
  | { error: { message: string } };

export interface StartupRecoveryNotice {
  kind: string;
  severity: "info" | "warning" | "error";
  message: string;
  action: string;
}

export interface Account {
  id: string;
  label: string;
  server: string;
  port: number;
  username: string;
  domain: string;
  authId: string;
  hasPassword?: boolean;
  displayName: string;
  dialingPrefix: string;
  proxy: string;
  transport: Transport;
  srtp: SrtpMode;
  iceEnabled: boolean;
  stunServer: string;
  keepAlive: number;
  registerRefresh: number;
  publishPresence: boolean;
  enabled: boolean;
  registrationStatus?: RegistrationStatus;
}

export interface AccountPayload {
  label: string;
  server: string;
  port: number;
  username: string;
  domain: string;
  authId: string;
  password?: string;
  displayName: string;
  dialingPrefix: string;
  proxy: string;
  transport: Transport;
  srtp: SrtpMode;
  iceEnabled: boolean;
  stunServer: string;
  keepAlive: number;
  registerRefresh: number;
  publishPresence: boolean;
  enabled: boolean;
}
export type CallDirection = "outgoing" | "incoming";
export type CallMediaSecurity = "udpRtp" | "tcpRtp" | "tlsRtp" | "tlsSrtp";

export interface CallStateEvent {
  callId: number;
  state: string;
  localVideoEnabled?: boolean;
  remoteOfferedVideo?: boolean;
  videoNegotiated?: boolean;
  mediaSecurity?: CallMediaSecurity;
  mediaError?: "secureAudioNegotiationFailed";
}

export type CallState =
  | "idle"
  | "dialing"
  | "ringing"
  | "early"
  | "connecting"
  | "connected"
  | "onHold"
  | "transferring"
  | "disconnected";
export interface IncomingCallStatus {
  callId: number;
  state: CallState;
  direction: CallDirection;
}
export type CallHistoryType = "outgoing" | "incoming" | "missed" | "declined";

export interface ActiveCall {
  id: string;
  callId: number;
  remoteUri: string;
  remoteName: string;
  remoteNumber: string;
  direction: CallDirection;
  state: CallState;
  startedAt: string | null;
  connectedAt: string | null;
  durationSecs: number;
  isMuted: boolean;
  isOnHold: boolean;
  isRecording: boolean;
  isEncrypted: boolean;
  mediaSecurity?: CallMediaSecurity;
  inConference: boolean;
  localVideoEnabled: boolean;
  remoteOfferedVideo: boolean;
  videoNegotiated: boolean;
  videoCodec?: string | null;
  remoteMediaStarted?: boolean;
  accountId: string;
}

export interface ActiveAudioDevice {
  activeName: string | null;
  switchPending: boolean;
  followsDefault: boolean;
}

export interface CallQualityDiagnostics {
  rtpQualityIssues?: string[];
  activeInputDevice?: ActiveAudioDevice;
  activeOutputDevice?: ActiveAudioDevice;
  rtpInputDeviceAvailable?: boolean;
  rtpOutputDeviceAvailable?: boolean;
  rtpInputDeviceErrors?: number;
  rtpOutputDeviceErrors?: number;
  rtpOutputRecoveries?: number;
  callId: number;
  state: CallState;
  codec: string;
  durationSecs: number;
  localPort: number;
  hasRemoteAddr: boolean;
  isMuted: boolean;
  isOnHold: boolean;
  rtpTxExpected: boolean;
  rtpRxExpected: boolean;
  recvPackets: number;
  rtpRxWrongPayloads: number;
  rtpRxInvalidPayloadSizes: number;
  rtpInputOverruns: number;
  rtpInputLatencyDrops: number;
  rtpInputStarvationFrames: number;
  rtpInputStarvationSamples: number;
  rtpInputDriftExpandedFrames: number;
  rtpInputDriftCompressedFrames: number;
  rtpInputQueueDepthSamples: number;
  rtpInputLimiterHits: number;
  rtpInputProcessedSamples: number;
  rtpUplinkRmsDbfs: number | null;
  rtpUplinkPeakDbfs: number | null;
  rtpSendLateFrames: number;
  rtpTxPackets: number;
  rtpTxWouldBlock: number;
  rtpTxErrors: number;
  rtpOutputUnderruns: number;
  rtpRemoteSourceChanges: number;
  jbPacketsReceived: number;
  jbPacketsPlayed: number;
  jbPacketsLost: number;
  jbPacketsLate: number;
  jbPacketsDuplicate: number;
  jbUnderruns: number;
  jbCurrentDepth: number;
  jbPacketsAccepted: number;
  jbTargetDepth: number;
  jbNetworkGapFrames: number;
  jbPlcGenerated: number;
  jbEmptyFrames: number;
  jbPrefetchFrames: number;
  jbRebufferEvents: number;
  jbRebufferFrames: number;
  jbCapacityDiscards: number;
  jbIntentionalDiscards: number;
  jbStreamResets: number;
  jbManualResets: number;
  jbSsrcSwitches: number;
  jbInterarrivalJitterTicks: number;
  jbInterarrivalJitterPeakTicks: number;
}

export type MyDayRange = "today" | "yesterday" | "last7" | "last30";

export interface MyDayQuery {
  range: MyDayRange;
  accountId: string | null;
}

export interface MyDaySession {
  startMs: number;
  endMs: number | null;
}

export interface MyDayCalls {
  answered: number;
  missed: number;
  declined: number;
  outgoing: number;
  connected: number;
  talkSecs: number;
  longestSecs: number;
  autoAnswers: number;
  manualAnswers: number;
  timedAnswers: number;
  withinTenSecs: number;
  medianAnswerMs: number | null;
}

export interface MyDayReminders {
  scheduled: number;
  completed: number;
  overdue: number;
  nextDueMs: number | null;
}

export interface MyDaySummary {
  previousStartMs: number;
  startMs: number;
  endMs: number;
  asOfMs: number;
  refreshAtMs: number;
  sessions: MyDaySession[];
  calls: MyDayCalls;
  previousCalls: MyDayCalls;
  hourly: number[];
  reminders: MyDayReminders;
}

export interface CallRecord {
  id: string;
  remoteName: string;
  remoteNumber: string;
  callType: CallHistoryType;
  startedAt: string;
  durationSecs: number;
  accountId: string;
}

export type CallEndReason =
  | "localHangup" | "localDecline" | "remoteBye" | "remoteCancel"
  | "setupTimeout" | "sipFailure" | "mediaFailure" | "transportFailure"
  | "signalingTimeout" | "localRedirect" | "transfer" | "unknown";

export type AnswerAckStatus =
  | "notExpected" | "unconfirmed" | "received" | "timedOut" | "receivedLate";

export interface AnswerAudioPreferences {
  microphoneMuted: boolean;
  speakerMuted: boolean;
}

export type CallActionSource =
  | "mainWindow" | "incomingWindow" | "hotkey" | "autoAnswer" | "remotePeer" | "application";

/** Decline is valid only for a still-ringing incoming call. Rust derives the window identity. */
export type HangupTrigger = "application" | "decline";

export type CallProgressStage =
  | "setup" | "proceeding" | "ringing" | "earlyMedia" | "answering" | "mediaReady" | "connected" | "answerAcknowledged";

export interface CallRtpCounters {
  rxPackets: number;
  txPackets: number;
  networkGapFrames: number;
}

export interface CallRtpPhases {
  beforeAnswer: CallRtpCounters | null;
  afterAnswer: CallRtpCounters | null;
}

/** Directions at answer and local packet observations relative to that instant. */
export interface CallRtpStartup {
  connectedDurationMs: number;
  rxExpected: boolean;
  txExpected: boolean;
  firstRxMs: number | null;
  firstTxMs: number | null;
  rxPacketsFirst3s: number;
  txPacketsFirst3s: number;
}

export type CallMediaIssue =
  | "noIncomingRtp" | "noOutgoingRtp" | "microphoneCapture" | "playbackStalled"
  | "inputDevice" | "outputDevice" | "inputBuffer" | "outputBuffer"
  | "networkLoss" | "sendError" | "receiveContract";

export interface CallMediaSample {
  elapsedMs: number;
  finalSample: boolean;
  rxPackets: number;
  txPackets: number;
  inputCallbacks: number;
  outputCallbacks: number;
  networkGapFrames: number;
  rxExpected: boolean;
  txExpected: boolean;
  held: boolean;
  muted: boolean;
  issues: CallMediaIssue[];
}

export interface CompletedCallReport {
  schemaVersion: 1 | 2;
  reportId: string;
  appVersion: string;
  buildId: string | null;
  buildRevision: string | null;
  launchId: string;
  direction: CallDirection;
  startedAt: string;
  endedAt: string;
  connectedAt: string | null;
  endReason: CallEndReason;
  answerSource?: CallActionSource | null;
  endSource?: CallActionSource | null;
  furthestStage?: CallProgressStage | null;
  rtpPhases?: CallRtpPhases | null;
  rtpStartup?: CallRtpStartup | null;
  sipStatus: number | null;
  answerAck: AnswerAckStatus;
  media: CallMediaSample[];
  mediaTruncated: boolean;
}

export type OperatorNoteFilter = "open" | "completed" | "all";

export interface OperatorNoteContext {
  contactId?: string | null;
  callRecordId?: string | null;
  accountId?: string | null;
  subjectName?: string | null;
  subjectNumber?: string | null;
}

export interface OperatorNote {
  id: string;
  body: string;
  dueAtUtc: string | null;
  createdAt: string;
  updatedAt: string;
  completedAt: string | null;
  notificationAttemptedAt: string | null;
  contactId: string | null;
  callRecordId: string | null;
  accountId: string | null;
  subjectName: string | null;
  subjectNumber: string | null;
}

export interface OperatorNotePayload extends OperatorNoteContext {
  body: string;
  dueAtUtc: string | null;
}

export interface OperatorNoteSummary {
  openCount: number;
  dueCount: number;
  completedCount: number;
}

export interface OperatorReminderDueEvent {
  count: number;
}

export interface DtmfPayload {
  callId: number;
  digits: string;
}

export interface TransferPayload {
  callId: number;
  targetNumber: string;
  attended: boolean;
}

export interface IncomingRedirectPayload {
  callId: number;
  targetNumber: string;
}

export type PresenceStatus = "unknown" | "offline" | "online" | "away" | "busy" | "onThePhone";

export interface Contact {
  id: string;
  name: string;
  number: string;
  phone: string;
  mobile: string;
  email: string;
  company: string;
  notes: string;
  starred: boolean;
  presence: PresenceStatus;
  avatarUrl: string;
}

export interface ContactPayload {
  name: string;
  number: string;
  phone: string;
  mobile: string;
  email: string;
  company: string;
  notes: string;
  starred: boolean;
}

export interface ImportRowError {
  row: number;
  message: string;
}

export interface ImportContactsResult {
  imported: number;
  errors: ImportRowError[];
}

export type CallPopupKind = "incomingCall";
export type CallPopupLifecycleStatus =
  | "ready"
  | "invalid_route"
  | "runtime_error"
  | "unhandled_rejection";
export interface PhysicalWindowPosition { x: number; y: number }
/** A null position presents the call inside the main window. */
export type CallPopupPlacement = PhysicalWindowPosition | null;
export interface CallPopupPlacementRequest {
  label: string;
  kind: CallPopupKind;
  savedPosition: PhysicalWindowPosition | null;
  randomize: boolean;
  focus: boolean;
  bringMainToFront: boolean;
}

export type Theme = "light" | "dark" | "rose" | "system";
export type DtmfMethod = "auto" | "rfc2833" | "sipInfo" | "inband";
export type RecordingFormat = "mp3" | "wav";
export type AutoAnswerMode = "off" | "button" | "always";
export type AnswerHotkey =
  | "F1"
  | "F2"
  | "F3"
  | "F4"
  | "F5"
  | "F6"
  | "F7"
  | "F8"
  | "F9"
  | "F10"
  | "F11"
  | "F12";
export type CallForwardingMode = "no" | "always" | "busy" | "noAnswer";
export type DenyIncomingMode = "no" | "button" | "always";
export type DefaultListAction = "default" | "call" | "chat";
export type UpdateInterval = "never" | "daily" | "weekly" | "monthly";
export type TimeFormat = "24h" | "12h";

export interface AppSettings {
  singleCallMode: boolean;
  theme: Theme;
  language: string;
  startMinimized: boolean;
  alwaysOnTop: boolean;
  runAtStartup: boolean;
  checkUpdates: UpdateInterval;
  timeFormat: TimeFormat;
  historyShowDate: boolean;

  audioRingDevice: string;
  audioOutputDevice: string;
  audioInputDevice: string;
  micAmplification: boolean;
  swLevelAdjustment: boolean;
  volumeRing: number;
  volumeOutput: number;
  volumeInput: number;

  audioCodecs: string;
  vad: boolean;
  ec: boolean;
  forceCodec: boolean;
  opusStereo: boolean;

  ringtone: string;

  recordingPath: string;
  recordingFormat: RecordingFormat;
  autoRecording: boolean;
  recordingButton: boolean;

  dtmfMethod: DtmfMethod;
  autoAnswer: AutoAnswerMode;
  autoAnswerDelay: number;
  answerHotkey: AnswerHotkey;
  doNotDisturb: boolean;
  callWaiting: boolean;
  callForwarding: CallForwardingMode;
  forwardingNumber: string;
  forwardingDelay: number;
  denyIncoming: DenyIncomingMode;

  enableNotifications: boolean;
  enableSounds: boolean;
  bringToFrontOnIncoming: boolean;
  randomPopupPosition: boolean;

  sourcePort: number;
  rport: boolean;
  rtpPortMin: number;
  rtpPortMax: number;
  dnsSrv: boolean;
  nameserver: string;
  enableStun: boolean;
  stunServer: string;
  handleIpChanges: boolean;

  enableSrtp: boolean;

  handleMediaButtons: boolean;
  headsetSupport: boolean;
  enableLogFile: boolean;
  enableLocalAccount: boolean;
  disableMessaging: boolean;
  multiMonitorSupport: boolean;
  sendCrashReport: boolean;
  localDtmf: boolean;
  usersDirectory: string;
  defaultListAction: DefaultListAction;

  featureCodePickup: string;
  featureCodeBlindTransfer: string;
  featureCodeAttendedTransfer: string;
  enableFeatureCodePickup: boolean;
  enableFeatureCodeBlindTransfer: boolean;
  enableFeatureCodeAttendedTransfer: boolean;

  selectedAccountId: string;

  videoCaptureDevice: string;
  videoCodec: string;
  videoH264: boolean;
  videoH263: boolean;
  videoVp8: boolean;
  videoVp9: boolean;
  videoBitrate: number;
}

export interface AudioDevice {
  id: string;
  name: string;
  isInput: boolean;
  isOutput: boolean;
  isDefault: boolean;
}

export type MessageDirection = "outgoing" | "incoming";
export type MessageStatus = "pending" | "sent" | "delivered" | "failed";

export interface Message {
  id: string;
  threadId: string;
  remoteNumber: string;
  remoteName: string;
  direction: MessageDirection;
  content: string;
  timestamp: string;
  status: MessageStatus;
  accountId: string;
}

export interface MessagePayload {
  remoteNumber: string;
  content: string;
  accountId: string;
}

export interface MessageThread {
  id: string;
  remoteNumber: string;
  remoteName: string;
  lastMessage: string;
  lastTimestamp: string;
  unreadCount: number;
  accountId: string;
}

export interface IncomingMessageEvent {
  id: string;
  remoteNumber: string;
  remoteName: string;
  content: string;
  timestamp: string;
  accountId: string;
}

export interface IncomingCallEvent {
  callId: number;
  remoteNumber: string;
  remoteName: string;
  remoteUri: string;
  remoteOfferedVideo: boolean;
}

export interface ConferenceParticipant {
  callId: number;
  remoteNumber: string;
  remoteName: string;
  isMuted: boolean;
  joinedAt: string;
}

export interface Conference {
  id: string;
  participants: ConferenceParticipant[];
  startedAt: string;
  isRecording: boolean;
}
