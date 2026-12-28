import { clsx } from "clsx";
import { CircleAlert, Loader2, LockOpen } from "lucide-react";
import { useId } from "react";
import type { RegistrationStatus } from "../types";
import type { SipConnectionPreset } from "../utils/productCapabilities";
import { getRegistrationStatusAction, registrationActionError, type RegistrationStatusAction } from "../utils/registrationStatusToggle";
import { HANDOVER_UNCONFIRMED } from "../utils/sipRegistration";

interface RegistrationStatusButtonProps {
  preset?: SipConnectionPreset;
  status: RegistrationStatus;
  canToggle: boolean;
  pendingAction: RegistrationStatusAction | null;
  blockedByOtherAccount: boolean;
  errorMessage: string | null;
  operationError: string | null;
  onToggle: () => void;
}

interface RegistrationStatusPresentation {
  label: string;
  description: string;
  title: string;
  announcement: string;
  tone: "online" | "offline" | "busy" | "error";
  busy: boolean;
  error: boolean;
}

function getRegistrationStatusPresentation({
  preset,
  status,
  canToggle,
  pendingAction,
  blockedByOtherAccount,
  errorMessage,
  operationError,
}: Omit<
  RegistrationStatusButtonProps,
  "onToggle"
>): RegistrationStatusPresentation {
  const online = status === "registered";

  if (!canToggle) {
    if (preset) {
      return {
        label: "Disabled",
        description: "Enable this SIP account in Settings to change its status.",
        title: "Enable this SIP account in Settings",
        announcement: "The selected SIP account is disabled.",
        tone: "offline",
        busy: false,
        error: false,
      };
    }
    return {
      label: "No account",
      description: "Add a SIP account to enable status control.",
      title: "Add a SIP account to enable status control",
      announcement: "SIP status control unavailable. Add a SIP account.",
      tone: "offline",
      busy: false,
      error: false,
    };
  }

  if (blockedByOtherAccount) {
    return {
      label: "Wait…",
      description: "Finishing a SIP status change for another account.",
      title: "Finishing another SIP status change",
      announcement: "Finishing a SIP status change for another account.",
      tone: "busy",
      busy: true,
      error: false,
    };
  }

  if (pendingAction === "go-offline" || status === "unregistering") {
    return {
      label: "Wait…",
      description: "Disconnecting the SIP account.",
      title: "Going offline",
      announcement: "Disconnecting the SIP account.",
      tone: "busy",
      busy: true,
      error: false,
    };
  }

  if (pendingAction === "go-online" || status === "registering") {
    return {
      label: "Wait…",
      description: "Connecting the SIP account.",
      title: "Going online",
      announcement: "Connecting the SIP account.",
      tone: "busy",
      busy: true,
      error: false,
    };
  }

  if (online) {
    const failedDescription = operationError
      ? ` Last action failed: ${operationError}`
      : "";
    return {
      label: "Online",
      description: `Current status Online. Press to go offline.${failedDescription}`,
      title: operationError
        ? `Online — ${operationError}`
        : "Go offline",
      announcement: operationError
        ? `SIP status Online. ${operationError} Press to retry.`
        : "SIP status Online. Press to go offline.",
      tone: operationError ? "error" : "online",
      busy: false,
      error: Boolean(operationError),
    };
  }

  if (status === "unregisterFailed") {
    const reason = errorMessage ?? "The SIP server did not confirm disconnection.";
    const feedback = reason === registrationActionError("go-offline", null)
      ? reason
      : `${reason} Press to retry going offline.`;
    return {
      label: "Retry",
      description: feedback,
      title: errorMessage ?? operationError ?? "Retry going offline",
      announcement: feedback,
      tone: "error", busy: false, error: true,
    };
  }
  const failure = errorMessage ?? operationError;
  if (failure === HANDOVER_UNCONFIRMED) {
    return {
      label: "Offline", description: HANDOVER_UNCONFIRMED,
      title: HANDOVER_UNCONFIRMED, announcement: HANDOVER_UNCONFIRMED,
      tone: "error", busy: false, error: true,
    };
  }
  if (failure) {
    return {
      label: "Offline",
      description: `Current status Offline. Registration failed: ${failure}. Press to retry.`,
      title: `Offline — ${failure}. Click to retry.`,
      announcement: `SIP status Offline. Registration failed: ${failure}. Press to retry.`,
      tone: "error",
      busy: false,
      error: true,
    };
  }

  return {
    label: "Offline",
    description: "Current status Offline. Press to go online.",
    title: "Go online",
    announcement: "SIP status Offline. Press to go online.",
    tone: "offline",
    busy: false,
    error: false,
  };
}

export function RegistrationStatusButton({
  preset,
  status,
  canToggle,
  pendingAction,
  blockedByOtherAccount,
  errorMessage,
  operationError,
  onToggle,
}: RegistrationStatusButtonProps) {
  const descriptionId = useId();
  const presentation = getRegistrationStatusPresentation({
    preset,
    status,
    canToggle,
    pendingAction,
    blockedByOtherAccount,
    errorMessage,
    operationError,
  });
  const disabled = !canToggle || presentation.busy;
  const online = status === "registered";
  const retryDisconnect = !disabled && status === "unregisterFailed";
  const canConnect = !disabled && getRegistrationStatusAction(status) === "go-online";

  return (
    <>
      <button
        type="button"
        onClick={onToggle}
        disabled={disabled}
        aria-label="SIP online status"
        aria-describedby={descriptionId}
        aria-pressed={status === "unregisterFailed" ? undefined : online}
        aria-busy={presentation.busy}
        title={presentation.title}
        className={clsx(
          "peer inline-flex h-6 w-[60px] shrink-0 items-center justify-center gap-1 rounded-lg border px-0.5 text-[9px] font-medium outline-none",
          "shadow-[inset_0_1px_0_rgba(255,255,255,0.06),0_3px_10px_rgba(0,0,0,0.18)]",
          "transition-[transform,background-color,border-color,box-shadow,color] duration-150 ease-out",
          "focus-visible:ring-2 focus-visible:ring-primary-400/60 focus-visible:ring-offset-1 focus-visible:ring-offset-surface-950",
          "motion-safe:enabled:active:translate-y-px motion-safe:enabled:active:scale-[0.97] motion-safe:enabled:active:shadow-none",
          "motion-reduce:transform-none motion-reduce:transition-none disabled:transform-none",
          presentation.tone === "online" &&
            "border-success-500/35 bg-success-500/10 text-success-300 enabled:hover:border-success-400/50 enabled:hover:bg-success-500/15",
          presentation.tone === "offline" &&
            "border-white/10 bg-white/5 text-surface-400 enabled:hover:border-white/20 enabled:hover:bg-white/10 enabled:hover:text-surface-200",
          presentation.tone === "busy" &&
            "cursor-wait border-warning-500/35 bg-warning-500/10 text-warning-300",
          presentation.tone === "error" &&
            "border-danger-500/35 bg-danger-500/10 text-danger-300 enabled:hover:border-danger-400/55 enabled:hover:bg-danger-500/15",
          !canToggle && "cursor-not-allowed opacity-60",
        )}
      >
        {presentation.busy ? (
          <Loader2
            size={10}
            className="shrink-0 animate-spin motion-reduce:animate-none"
            aria-hidden="true"
          />
        ) : presentation.error ? (
          <CircleAlert size={10} className="shrink-0" aria-hidden="true" />
        ) : canToggle ? (
          <span
            aria-hidden="true"
            className={clsx(
              "h-1.5 w-1.5 shrink-0 rounded-full",
              online ? "bg-success-400" : "bg-surface-500",
            )}
          />
        ) : null}
        <span className="whitespace-nowrap">{presentation.label}</span>
      </button>
      {retryDisconnect && (
        <span
          aria-hidden="true"
          className="pointer-events-none absolute left-0 top-full mt-2 hidden w-60 rounded-lg border border-danger-500/25 bg-surface-950 px-3 py-2 text-[11px] leading-snug text-danger-200 shadow-lg peer-hover:block peer-focus-visible:block"
        >
          {presentation.description}
        </span>
      )}
      {canConnect && preset?.srtp === "disabled" && (
        <>
          <span
            aria-hidden="true"
            data-tauri-drag-region
            title={preset.notice}
            className="absolute left-full ml-1 inline-flex items-center gap-0.5 whitespace-nowrap text-[9px] font-medium leading-tight text-warning-300"
          >
            <LockOpen size={10} className="pointer-events-none" />
            {preset.transport === "tls" ? "Plain audio" : "Unencrypted"}
          </span>
          <span
            aria-hidden="true"
            className="pointer-events-none absolute left-0 top-full mt-2 hidden w-60 rounded-lg border border-warning-500/25 bg-surface-950 px-3 py-2 text-[11px] leading-snug text-warning-100 shadow-lg peer-focus-visible:block"
          >
            {preset.notice}
          </span>
        </>
      )}
      <span id={descriptionId} className="sr-only">
        {presentation.description}
        {canConnect && preset && ` ${preset.notice}`}
      </span>
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {presentation.announcement}
      </span>
    </>
  );
}
