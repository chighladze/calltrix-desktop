import { clsx } from "clsx";
import {
  AlertTriangle,
  Loader2,
  Pencil,
  RefreshCw,
  Server,
  Trash2,
  Wifi,
  WifiOff,
} from "lucide-react";
import type { Account, RegistrationStatus } from "../types";
import { useId } from "react";
import { connectionPreset } from "../utils/productCapabilities";
import { getRegistrationStatusAction } from "../utils/registrationStatusToggle";
import { settingsRegistrationError } from "../utils/sipRegistration";
import { formatSipLabel } from "../utils/sipLabel";
import { AlphaNetworkNotice } from "./AlphaNetworkNotice";

interface SipAccountCardProps {
  account: Account;
  status: RegistrationStatus;
  unregisterFailureMessage?: string;
  unsupportedCapabilities: string[];
  onEdit: () => void;
  onDelete: () => void;
  onPrimaryAction: () => void;
}

interface RegistrationPresentation {
  label: string;
  actionLabel: string;
  description: string;
  tone: "online" | "offline" | "busy" | "error";
  busy: boolean;
}

function getRegistrationPresentation(
  account: Account,
  status: RegistrationStatus,
  unregisterFailureMessage?: string,
): RegistrationPresentation {
  if (status === "unregistering") {
    return {
      label: "Disconnecting",
      actionLabel: "Disconnecting…",
      description: "Waiting for the SIP server to confirm disconnection",
      tone: "busy",
      busy: true,
    };
  }
  if (status === "unregisterFailed") {
    return {
      label: "Disconnection unconfirmed",
      actionLabel: "Retry disconnect",
      description: unregisterFailureMessage ?? "The SIP server has not confirmed that this account is offline",
      tone: "error",
      busy: false,
    };
  }
  if (!account.enabled && status !== "registered") {
    return {
      label: "Disabled",
      actionLabel: "Enable in settings",
      description: "Enable this account before connecting",
      tone: "offline",
      busy: false,
    };
  }
  if (status === "registered") {
    return {
      label: "Online",
      actionLabel: "Disconnect",
      description: "Registered with the SIP server",
      tone: "online",
      busy: false,
    };
  }
  if (status === "registering") {
    return {
      label: "Connecting",
      actionLabel: "Connecting...",
      description: "Registering the account",
      tone: "busy",
      busy: true,
    };
  }
  if (typeof status === "object") {
    return {
      label: "Connection error",
      actionLabel: "Retry connection",
      description: settingsRegistrationError(status.error.message),
      tone: "error",
      busy: false,
    };
  }
  return {
    label: "Offline",
    actionLabel: "Connect",
    description: "Not registered with the SIP server",
    tone: "offline",
    busy: false,
  };
}

export function SipAccountCard({
  account,
  status,
  unregisterFailureMessage,
  unsupportedCapabilities,
  onEdit,
  onDelete,
  onPrimaryAction,
}: SipAccountCardProps) {
  const requiresRemediation = unsupportedCapabilities.length > 0;
  const preset = connectionPreset(account);
  const networkNoticeId = useId();
  const showNotice = getRegistrationStatusAction(status) === "go-online" &&
    account.enabled && !requiresRemediation && preset !== undefined;
  const needsSettingsReview = status !== "unregisterFailed" && status !== "unregistering" && (requiresRemediation || !account.enabled);
  const presentation = getRegistrationPresentation(account, status, unregisterFailureMessage);
  const isRegistered = status === "registered";
  const hasRegistrationError = presentation.tone === "error";
  const fullLabel = account.label.trim() || "Unnamed Account";
  const displayLabel = formatSipLabel(fullLabel);
  const sipAddress = `${account.username}@${account.server}:${account.port}`;
  const dialingPrefix = account.dialingPrefix.trim() || "Not set";

  const actionLabel = needsSettingsReview
    ? (requiresRemediation ? "Review settings" : "Enable in settings")
    : presentation.actionLabel;

  const actionIcon = needsSettingsReview ? (
    <AlertTriangle size={14} aria-hidden="true" />
  ) : presentation.busy ? (
    <Loader2
      size={14}
      className="animate-spin motion-reduce:animate-none"
      aria-hidden="true"
    />
  ) : hasRegistrationError ? (
    <RefreshCw size={14} aria-hidden="true" />
  ) : isRegistered ? (
    <WifiOff size={14} aria-hidden="true" />
  ) : (
    <Wifi size={14} aria-hidden="true" />
  );

  return (
    <article
      aria-label={`SIP account ${fullLabel}`}
      className="overflow-hidden rounded-2xl border border-white/10 bg-surface-900/70 shadow-[0_16px_36px_-28px_rgba(0,0,0,0.95)]"
    >
      <div className="p-3.5">
        <div className="flex min-w-0 items-start gap-3">
          <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-primary-500/20 bg-primary-500/10 text-primary-300">
            <Server size={18} aria-hidden="true" />
          </div>

          <div className="min-w-0 flex-1 pt-0.5">
            <h3
              className="truncate text-sm font-semibold text-white"
              title={fullLabel}
            >
              {displayLabel}
            </h3>
            <p className="mt-0.5 text-[10px] text-surface-500">SIP account</p>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              onClick={onEdit}
              aria-label={`Edit ${fullLabel}`}
              title="Edit account"
              className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-white/5 bg-white/[0.03] text-surface-400 transition-colors hover:border-white/10 hover:bg-white/[0.07] hover:text-white focus:outline-none focus-visible:ring-2 focus-visible:ring-primary-400/60"
            >
              <Pencil size={13} aria-hidden="true" />
            </button>
            <button
              type="button"
              onClick={onDelete}
              aria-label={`Delete ${fullLabel}`}
              title="Delete account"
              className="inline-flex h-7 w-7 items-center justify-center rounded-lg border border-danger-500/10 bg-danger-500/5 text-danger-400 transition-colors hover:border-danger-500/25 hover:bg-danger-500/10 hover:text-danger-300 focus:outline-none focus-visible:ring-2 focus-visible:ring-danger-400/60"
            >
              <Trash2 size={13} aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="mt-3 rounded-xl border border-white/[0.06] bg-surface-950/35 px-3 py-2.5">
          <p className="text-[9px] font-medium uppercase tracking-[0.12em] text-surface-500">
            SIP address
          </p>
          <p className="mt-1 truncate font-mono text-[11px] text-surface-200" title={sipAddress}>
            {sipAddress}
          </p>
        </div>

        <dl className="mt-2 grid grid-cols-2 gap-2">
          <div className="min-w-0 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3 py-2">
            <dt className="text-[9px] font-medium uppercase tracking-[0.12em] text-surface-500">
              Transport
            </dt>
            <dd className="mt-0.5 text-xs font-medium text-surface-200">
              {preset?.label ?? (account.transport === "udpTcp" ? "UDP + TCP" : account.transport.toUpperCase())}
            </dd>
          </div>
          <div className="min-w-0 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3 py-2">
            <dt className="text-[9px] font-medium uppercase tracking-[0.12em] text-surface-500">
              Dial prefix
            </dt>
            <dd
              className={clsx(
                "mt-0.5 truncate text-xs font-medium",
                account.dialingPrefix.trim()
                  ? "text-surface-200"
                  : "text-surface-500",
              )}
              title={dialingPrefix}
            >
              {dialingPrefix}
            </dd>
          </div>
        </dl>

        {showNotice && <AlphaNetworkNotice id={networkNoticeId} preset={preset} />}
        {requiresRemediation && (
          <div
            className="mt-2 flex items-start gap-2 rounded-xl border border-warning-500/20 bg-warning-500/[0.08] px-3 py-2.5 text-warning-200"
            title={unsupportedCapabilities.join("; ")}
          >
            <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
            <div className="min-w-0">
              <p className="text-[10px] font-semibold">Settings need attention</p>
              <p className="mt-0.5 break-words text-[9px] leading-relaxed text-warning-200/70">
                {unsupportedCapabilities.join("; ")}
              </p>
            </div>
          </div>
        )}
      </div>

      <div className="border-t border-white/[0.07] bg-surface-950/20 px-3.5 py-3">
        <div className="mb-2.5 flex min-w-0 items-start gap-2" aria-live="polite">
          {presentation.busy ? (
            <Loader2
              size={14}
              className="mt-0.5 shrink-0 animate-spin text-warning-400 motion-reduce:animate-none"
              aria-hidden="true"
            />
          ) : (
            <span
              aria-hidden="true"
              className={clsx(
                "mt-1 h-2 w-2 shrink-0 rounded-full",
                presentation.tone === "online" &&
                  "bg-success-400 shadow-[0_0_10px_rgba(74,222,128,0.5)]",
                presentation.tone === "offline" && "bg-surface-500",
                presentation.tone === "error" && "bg-danger-400",
              )}
            />
          )}
          <div className="min-w-0">
            <p
              className={clsx(
                "text-[11px] font-semibold",
                presentation.tone === "online" && "text-success-300",
                presentation.tone === "offline" && "text-surface-300",
                presentation.tone === "busy" && "text-warning-300",
                presentation.tone === "error" && "text-danger-300",
              )}
            >
              {presentation.label}
            </p>
            <p className="break-words text-[9px] leading-relaxed text-surface-500">
              {presentation.description}
            </p>
          </div>
        </div>

        <button
          type="button"
          onClick={onPrimaryAction}
          disabled={presentation.busy}
          aria-busy={presentation.busy}
          aria-label={`${actionLabel} for ${fullLabel}`}
          aria-describedby={showNotice ? networkNoticeId : undefined}
          className={clsx(
            "flex h-9 w-full items-center justify-center gap-2 rounded-xl border text-xs font-semibold transition-all",
            "focus:outline-none focus-visible:ring-2 focus-visible:ring-primary-400/60 disabled:cursor-wait disabled:opacity-65",
            needsSettingsReview &&
              "border-warning-500/25 bg-warning-500/10 text-warning-200 hover:bg-warning-500/15",
            !needsSettingsReview &&
              isRegistered &&
              "border-white/10 bg-white/[0.05] text-surface-200 hover:bg-white/[0.09] hover:text-white",
            !needsSettingsReview &&
              !isRegistered &&
              "border-primary-500/35 bg-primary-500/15 text-primary-200 hover:border-primary-400/45 hover:bg-primary-500/20",
          )}
        >
          {actionIcon}
          {actionLabel}
        </button>
      </div>
    </article>
  );
}
