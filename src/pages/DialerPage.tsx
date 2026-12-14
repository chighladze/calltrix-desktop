import { AudioVolumeRail } from "../components/AudioVolumeRail";
import { clsx } from "clsx";
import { BellOff, Loader2, Mic, Plus, RotateCcw, UserPlus, Volume2, X as XIcon } from "lucide-react";
import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type Ref } from "react";
import { useNavigate } from "react-router-dom";
import { ActiveCallView } from "../components/ActiveCallView";
import { AudioLevelMeter } from "../components/AudioLevelMeter";
import { AnimatedDialInput } from "../components/AnimatedDialInput";
import { CallControls, type CallControlsHandle } from "../components/CallControls";
import { ContactDialog } from "../components/ContactDialog";
import { DialInputBackspaceButton } from "../components/DialInputBackspaceButton";
import { DialPad } from "../components/DialPad";
import { DialerDialog } from "../components/DialerDialog";
import { MicrophoneResetButton } from "../components/MicrophoneResetButton";
import { useCallStore } from "../store";
import { useAccountStore } from "../store/accountStore";
import { useAppStore } from "../store/appStore";
import { useVolumeSettings } from "../hooks/useVolumeSettings";
import { accountApi, callApi, settingsApi } from "../utils/api";
import { DIALER_ACCOUNT_SETTINGS_STATE } from "../utils/accountSettingsNavigation";
import { shouldSubmitCallFromKey } from "../utils/callSubmitKey";
import { getDialerReadiness } from "../utils/dialerReadiness";
import { getMicrophoneVolumeGuidance, isRecommendedMicrophoneConfiguration } from "../utils/microphoneVolume";
import { formatSipLabel } from "../utils/sipLabel";

export function DialerPage() {
  const navigate = useNavigate();
  const callControlsRef = useRef<CallControlsHandle>(null);
  const dialInputRef = useRef<HTMLInputElement>(null);
  const accountButtonRef = useRef<HTMLButtonElement>(null);
  const audioButtonRef = useRef<HTMLButtonElement>(null);
  const redialFocusFrameRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const accountRequestRef = useRef(0);
  const historyRequestRef = useRef(0);
  const liveRedialVersionRef = useRef(0);
  const lastObservedCallRef = useRef<number | null>(null);
  const dndSavingRef = useRef(false);
  const { dialInput, setDialInput, backspaceDialInput, clearDialInput, activeCalls } = useCallStore();
  const { accounts, setAccounts, selectedAccountId, setSelectedAccountId, getStatus, switchingAccountIds } = useAccountStore();
  const { settings, setSettings } = useAppStore();
  const [lastDialed, setLastDialed] = useState("");
  const [accountLoading, setAccountLoading] = useState(false);
  const [accountError, setAccountError] = useState<string | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [dndSaving, setDndSaving] = useState(false);
  const [dndError, setDndError] = useState<string | null>(null);
  const [showAddContact, setShowAddContact] = useState(false);
  const [showSipPicker, setShowSipPicker] = useState(false);
  const [showVolume, setShowVolume] = useState(false);
  const {
    speakerVolume: spkVol, microphoneVolume: micVol, microphoneBoost: micBoost,
    saveError: volumeSaveError, changeSpeakerVolume, changeMicrophoneVolume,
    changeMicrophoneBoost, resetMicrophoneToRecommended,
  } = useVolumeSettings("dialer");

  const requestAudioCall = useCallback(() => { callControlsRef.current?.placeAudioCall(); }, []);
  const handleRedial = useCallback(() => {
    const number = lastDialed.trim();
    if (!number) return;
    setDialInput(number);
    dialInputRef.current?.focus();
    if (redialFocusFrameRef.current !== null) window.cancelAnimationFrame(redialFocusFrameRef.current);
    redialFocusFrameRef.current = window.requestAnimationFrame(() => {
      redialFocusFrameRef.current = null;
      const input = dialInputRef.current;
      if (!input) return;
      input.focus();
      input.setSelectionRange(input.value.length, input.value.length);
    });
  }, [lastDialed, setDialInput]);
  const handleDialInputKeyDown = useCallback((event: KeyboardEvent<HTMLInputElement>) => {
    if (!shouldSubmitCallFromKey({ key: event.key, repeat: event.repeat, isComposing: event.nativeEvent.isComposing })) return;
    event.preventDefault();
    requestAudioCall();
  }, [requestAudioCall]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      accountRequestRef.current += 1;
      historyRequestRef.current += 1;
      if (redialFocusFrameRef.current !== null) window.cancelAnimationFrame(redialFocusFrameRef.current);
    };
  }, []);

  const loadAccounts = useCallback(async () => {
    const request = ++accountRequestRef.current;
    const previousAccounts = useAccountStore.getState().accounts;
    const previousSettings = useAppStore.getState().settings;
    const previousSelection = useAccountStore.getState().selectedAccountId;
    setAccountLoading(true);
    setAccountError(null);
    try {
      const [data, saved] = await Promise.all([accountApi.getAll(), settingsApi.get()]);
      if (!mountedRef.current || request !== accountRequestRef.current) return;
      // Another route, account edit or settings save may have published newer data.
      if (useAccountStore.getState().accounts === previousAccounts) setAccounts(data);
      if (useAppStore.getState().settings === previousSettings) setSettings(saved);
      if (previousSelection === null && useAccountStore.getState().selectedAccountId === null) {
        const currentAccounts = useAccountStore.getState().accounts;
        const currentSettings = useAppStore.getState().settings;
        const pick = currentAccounts.find(account => account.id === currentSettings?.selectedAccountId)
          ?? currentAccounts.find(account => account.enabled);
        if (pick) setSelectedAccountId(pick.id);
      }
    } catch {
      if (mountedRef.current && request === accountRequestRef.current) setAccountError("Dialer data could not be refreshed.");
    } finally {
      if (mountedRef.current && request === accountRequestRef.current) setAccountLoading(false);
    }
  }, [setAccounts, setSettings, setSelectedAccountId]);
  useEffect(() => { void loadAccounts(); }, [loadAccounts]);

  useEffect(() => {
    const outgoing = [...activeCalls].reverse().find(call => call.direction === "outgoing" && call.remoteNumber.trim());
    if (!outgoing || outgoing.callId === lastObservedCallRef.current) return;
    lastObservedCallRef.current = outgoing.callId;
    liveRedialVersionRef.current += 1;
    setLastDialed(outgoing.remoteNumber.trim());
    setHistoryError(null);
    setHistoryLoading(false);
  }, [activeCalls]);

  const loadRedial = useCallback(async () => {
    const request = ++historyRequestRef.current;
    const version = liveRedialVersionRef.current;
    if (lastObservedCallRef.current !== null) return;
    setHistoryLoading(true);
    setHistoryError(null);
    try {
      const records = await callApi.getHistory(20);
      if (!mountedRef.current || request !== historyRequestRef.current || version !== liveRedialVersionRef.current) return;
      const latest = records.find(record => record.callType === "outgoing" && record.remoteNumber.trim());
      setLastDialed(latest?.remoteNumber.trim() ?? "");
    } catch {
      if (mountedRef.current && request === historyRequestRef.current && version === liveRedialVersionRef.current) {
        setHistoryError("Redial history could not be loaded.");
      }
    } finally {
      if (mountedRef.current && request === historyRequestRef.current) setHistoryLoading(false);
    }
  }, []);
  useEffect(() => { void loadRedial(); }, [loadRedial]);

  const activeCall = activeCalls.find(call => call.state !== "disconnected" && !(call.direction === "incoming" && call.state === "ringing"))
    ?? activeCalls.find(call => call.state === "disconnected");
  const activeCallId = activeCall?.callId;
  useEffect(() => {
    if (activeCallId !== undefined) { setShowSipPicker(false); setShowVolume(false); setShowAddContact(false); }
  }, [activeCallId]);

  const toggleDnd = async () => {
    const before = useAppStore.getState().settings;
    if (!before || dndSavingRef.current) return;
    dndSavingRef.current = true;
    setDndSaving(true);
    setDndError(null);
    try {
      const saved = await settingsApi.patch({ doNotDisturb: !before.doNotDisturb });
      const current = useAppStore.getState().settings;
      if (current && current.doNotDisturb === before.doNotDisturb) {
        setSettings({ ...current, doNotDisturb: saved.doNotDisturb });
      }
    } catch {
      if (mountedRef.current) setDndError("Do Not Disturb was not saved. Previous setting retained.");
    } finally {
      dndSavingRef.current = false;
      if (mountedRef.current) setDndSaving(false);
    }
  };

  if (activeCall) return <ActiveCallView key={activeCall.callId} call={activeCall} />;
  const selectedAccount = accounts.find(account => account.id === selectedAccountId);
  const readiness = getDialerReadiness(selectedAccount, selectedAccountId ? getStatus(selectedAccountId) : "unregistered", switchingAccountIds.length > 0);
  const selectedAccountLabel = selectedAccount
    ? formatSipLabel(selectedAccount.label, `${selectedAccount.username}@${selectedAccount.server}`) : "Select SIP account";
  const microphoneGuidance = getMicrophoneVolumeGuidance(micVol, micBoost);
  const microphoneIsRecommended = isRecommendedMicrophoneConfiguration(micVol, micBoost);
  const isDnd = settings?.doNotDisturb ?? false;
  const loadingEmptyAccounts = accountLoading && accounts.length === 0;
  const openAccountSettings = () => navigate("/settings/account", { state: DIALER_ACCOUNT_SETTINGS_STATE });

  return (
    <div className="h-full overflow-x-hidden overflow-y-auto px-3 py-2 motion-safe:animate-fade-in">
      <div className="mx-auto flex min-h-full w-full max-w-[320px] flex-col gap-2">
        <div className="shrink-0 space-y-1">
          <div className="relative flex h-8 items-center justify-center">
            <button ref={accountButtonRef} type="button" onClick={accounts.length ? () => setShowSipPicker(true) : openAccountSettings}
              disabled={loadingEmptyAccounts || switchingAccountIds.length > 0} aria-busy={loadingEmptyAccounts || switchingAccountIds.length > 0}
              aria-label={loadingEmptyAccounts ? "Loading SIP accounts" : switchingAccountIds.length > 0 ? "Switching SIP account" : accounts.length ? "Select SIP account" : "Add SIP account"} aria-haspopup={accounts.length ? "dialog" : undefined}
              title={switchingAccountIds.length > 0 ? "Wait for the previous SIP account to disconnect" : accounts.length ? "Select SIP account" : "No SIP account configured. Open account settings."}
              className={clsx("inline-flex h-8 w-full max-w-[220px] items-center justify-center gap-1.5 rounded-full border px-3 text-[10px] shadow-sm transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80 disabled:opacity-60 sm:text-xs",
                accounts.length ? "border-white/10 bg-white/5 text-surface-200 backdrop-blur-md hover:bg-white/10 focus:border-white/20 focus:bg-white/10" : "border-primary-500/30 bg-primary-600/20 text-primary-300 hover:bg-primary-600/30 focus:border-primary-400/50 focus:bg-primary-600/30")}
            >
              {loadingEmptyAccounts ? <Loader2 size={13} className="motion-safe:animate-spin" aria-hidden="true" /> : !accounts.length && <Plus size={13} aria-hidden="true" />}
              <span className="truncate">{loadingEmptyAccounts ? "Loading SIP accounts…" : accounts.length ? selectedAccountLabel : "Add SIP account"}</span>
            </button>
            {accounts.length > 0 && <button type="button" onClick={openAccountSettings} aria-label="Add SIP account" title="Add account"
              className="absolute right-0 flex h-7 w-7 items-center justify-center rounded-full border border-white/10 bg-white/5 text-surface-300 backdrop-blur-md transition-all hover:bg-white/10 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80"><Plus size={13} aria-hidden="true" /></button>}
          </div>
          <p role="status" className={clsx("text-center text-[10px] leading-snug", readiness.ready ? "text-success-300" : "text-surface-400")}>
            {loadingEmptyAccounts ? "Loading SIP accounts…" : readiness.message}
          </p>
          {accountError && <p role="alert" className="text-center text-[10px] text-danger-300">{accountError} <button type="button" disabled={accountLoading} aria-label="Retry loading accounts" className="underline focus-visible:ring-2" onClick={() => void loadAccounts()}>Retry</button></p>}
        </div>

        <div className="relative shrink-0">
          <AnimatedDialInput inputRef={dialInputRef} value={dialInput} onChange={setDialInput} onKeyDown={handleDialInputKeyDown} />
          {dialInput && <>
            <button type="button" aria-label="Clear number" title="Clear number" onClick={() => { clearDialInput(); dialInputRef.current?.focus(); }}
              className="absolute inset-y-px left-px z-20 flex w-10 items-center justify-center rounded-l-[15px] border-r border-white/5 text-surface-400 hover:bg-white/5 hover:text-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80"><XIcon size={14} aria-hidden="true" /></button>
            <DialInputBackspaceButton onBackspace={backspaceDialInput} />
          </>}
        </div>
        <div className="flex min-h-[208px] max-h-[320px] flex-1">
          <DialPad flexible onSubmit={requestAudioCall} />
        </div>
        <div className="shrink-0 py-1"><CallControls
          ref={callControlsRef}
          selectedAccountId={selectedAccountId ?? ""}
          speakerVolume={spkVol}
          microphoneVolume={micVol}
          microphoneVolumeAriaValueText={microphoneGuidance.ariaValueText}
          microphoneVolumeTone={microphoneGuidance.tone}
          onSpeakerVolumeChange={changeSpeakerVolume}
          onMicrophoneVolumeChange={changeMicrophoneVolume}
        /></div>
        {volumeSaveError && !showVolume && (
          <p role="alert" className="text-center text-[10px] text-danger-300">{volumeSaveError}</p>
        )}
        <div className="grid shrink-0 grid-cols-4 gap-1">
          <ActionButton icon={<RotateCcw size={16} />} label="Redial" onClick={handleRedial} disabled={!lastDialed} busy={historyLoading} busyLabel="Loading…" />
          <ActionButton icon={<UserPlus size={16} />} label="Contact" ariaLabel="Add contact" onClick={() => setShowAddContact(true)} disabled={!dialInput.trim()} />
          <ActionButton buttonRef={audioButtonRef} icon={<Volume2 size={16} />} label="Audio" ariaLabel="Audio levels" onClick={() => setShowVolume(true)} />
          <ActionButton icon={<BellOff size={16} />} label="DND" ariaLabel="Do Not Disturb" onClick={() => void toggleDnd()} active={isDnd} pressed={isDnd} disabled={!settings || dndSaving} busy={dndSaving} busyLabel="Saving…" />
        </div>
        {dndError && <p role="alert" className="text-center text-[10px] text-danger-300">{dndError}</p>}
        {historyError && <p role="alert" className="text-center text-[10px] text-danger-300">{historyError} <button type="button" aria-label="Retry redial history" className="underline focus-visible:ring-2" onClick={() => void loadRedial()}>Retry</button></p>}
      </div>

      {showSipPicker && <DialerDialog title="Select SIP account" onClose={() => setShowSipPicker(false)} returnFocusRef={accountButtonRef}>
        <div className="space-y-1">
          {accounts.map((account, index) => <button key={account.id} type="button" aria-pressed={account.id === selectedAccountId}
            data-dialog-initial-focus={account.id === selectedAccountId || (!selectedAccount && index === 0) ? "true" : undefined}
            onClick={() => { setSelectedAccountId(account.id); setShowSipPicker(false); }}
            className={clsx("w-full rounded-lg border px-3 py-2 text-left text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80", account.id === selectedAccountId ? "border-primary-500/40 bg-primary-600/20 text-primary-200" : "border-white/10 bg-white/5 text-surface-200 hover:bg-white/10")}>
            <span className="block truncate font-medium">{formatSipLabel(account.label, `${account.username}@${account.server}`)}</span>
            <span className="mt-1 block text-[10px] text-surface-400">{getDialerReadiness(account, getStatus(account.id)).message}</span>
          </button>)}
        </div>
      </DialerDialog>}
      {showVolume && <DialerDialog title="Audio Levels" onClose={() => setShowVolume(false)} returnFocusRef={audioButtonRef}>
        <div className="space-y-3">
            <div className="space-y-3">
              <div className="flex items-center gap-2">
                <Volume2 size={12} className="text-surface-300 shrink-0" />
                <span className="text-[11px] text-surface-300 w-12 shrink-0">Speaker</span>
                <AudioVolumeRail orientation="horizontal" size="compact" ariaLabel="Speaker volume" title="Speaker volume" tone="speaker" value={spkVol} onChange={changeSpeakerVolume} />
                <span className="text-[11px] text-surface-300 w-10 text-right shrink-0">{spkVol}%</span>
              </div>

              <div className="space-y-1">
                <div className="flex items-center gap-2">
                  <Mic size={12} className="text-surface-300 shrink-0" />
                  <span className="text-[11px] text-surface-300 w-12 shrink-0">Mic</span>
                  <AudioVolumeRail orientation="horizontal" size="compact" ariaLabel="Microphone volume" ariaValueText={microphoneGuidance.ariaValueText} title={microphoneGuidance.description} tone={microphoneGuidance.tone} value={micVol} onChange={changeMicrophoneVolume} />
                  <span
                    className={clsx(
                      "text-[11px] w-10 text-right shrink-0 tabular-nums",
                      microphoneGuidance.textClassName,
                    )}
                  >
                    {micVol}%
                  </span>
                </div>
                <div className="flex justify-end">
                  <span
                    className={clsx(
                      "rounded-full border px-1.5 py-0.5 text-[9px] font-medium",
                      microphoneGuidance.badgeClassName,
                    )}
                    title={microphoneGuidance.description}
                  >
                    {microphoneGuidance.statusLabel}
                  </span>
                </div>
              </div>

            </div>

            {/* Real-time level meters */}
            <AudioLevelMeter type="speaker" />
            <AudioLevelMeter type="mic" />

            {/* Speaker test — loopback mic through speaker */}
            <div className="flex items-center gap-2">
              <SpeakerTestToggle />
              <button
                type="button"
                aria-pressed={micBoost}
                onClick={() => {
                  const next = !micBoost;
                  changeMicrophoneBoost(next);
                }}
                className={clsx(
                  "inline-flex items-center gap-1.5 mt-1 px-2.5 py-1.5 rounded-lg text-[10px] font-medium transition-colors border",
                  micBoost
                    ? "bg-accent-500/20 text-accent-300 border-accent-500/30"
                    : "bg-white/5 text-surface-400 hover:bg-white/10 hover:text-surface-200 border-transparent"
                )}
              >
                <Mic size={11} />
                <span>Boost</span>
                {micBoost && (
                  <span className="text-[9px] text-accent-300 animate-pulse">ON</span>
                )}
              </button>
            </div>
            <div className="flex justify-end">
              <MicrophoneResetButton
                compact
                isRecommended={microphoneIsRecommended}
                onClick={resetMicrophoneToRecommended}
              />
            </div>
            {volumeSaveError && (
              <p
                role="alert"
                aria-live="assertive"
                className="rounded-lg border border-danger-500/30 bg-danger-500/10 px-2 py-1.5 text-[9px] leading-relaxed text-danger-200"
              >
                {volumeSaveError}
              </p>
            )}
        </div>
      </DialerDialog>}
      {showAddContact && <ContactDialog initialNumber={dialInput.trim()} onClose={() => setShowAddContact(false)} onSaved={() => setShowAddContact(false)} />}
    </div>
  );
}

function SpeakerTestToggle() {
  const [active, setActive] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; void callApi.stopMicLoopback().catch(() => {}); };
  }, []);
  const toggleLoopback = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    try {
      if (active) await callApi.stopMicLoopback();
      else await callApi.startMicLoopback();
      if (mountedRef.current) setActive(!active);
      else if (!active) await callApi.stopMicLoopback();
    } catch {
      if (mountedRef.current) setError(active ? "Microphone test could not stop. Try again." : "Microphone test could not start. Check your audio device.");
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  };
  return <div className="min-w-0">
    <button type="button" onClick={() => void toggleLoopback()} disabled={busy} aria-busy={busy} aria-pressed={active} aria-label="Test microphone"
      className={clsx("mt-1 inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-[10px] font-medium focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80 disabled:opacity-60", active ? "border-primary-500/30 bg-primary-500/20 text-primary-300" : "border-white/10 bg-white/5 text-surface-300 hover:bg-white/10")}>
      <Volume2 size={11} /><span>{busy ? "Please wait…" : active ? "Stop test" : "Test microphone"}</span>
    </button>
    {error && <p role="alert" className="mt-1 text-[10px] text-danger-300">{error}</p>}
  </div>;
}

function ActionButton({ icon, label, ariaLabel, onClick, disabled = false, active = false, busy = false, busyLabel, pressed, buttonRef }: {
  icon: React.ReactNode; label: string; ariaLabel?: string; onClick: () => void;
  disabled?: boolean; active?: boolean; busy?: boolean; busyLabel?: string; pressed?: boolean; buttonRef?: Ref<HTMLButtonElement>;
}) {
  return <button ref={buttonRef} type="button" onClick={onClick} disabled={disabled} aria-label={ariaLabel ?? label} aria-busy={busy} aria-pressed={pressed}
    className={clsx("flex min-h-11 min-w-0 flex-col items-center justify-center gap-1 rounded-lg px-1 py-1.5 transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80", active ? "bg-primary-500/15 text-primary-300" : "text-surface-400 hover:bg-white/5 hover:text-white", disabled && "cursor-not-allowed opacity-40")}>
    {busy ? <Loader2 size={16} className="motion-safe:animate-spin" aria-hidden="true" /> : icon}<span className="text-[10px] font-medium">{busy ? busyLabel ?? label : label}</span>
  </button>;
}
