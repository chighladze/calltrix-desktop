import { clsx } from "clsx";
import { Lock, LockOpen } from "lucide-react";
import type { ActiveCall } from "../types";
import type { SipConnectionPreset } from "../utils/productCapabilities";

export function AlphaNetworkNotice({ id, preset }: { id: string; preset: SipConnectionPreset }) {
  return (
    <p
      id={id}
      role="note"
      aria-live="polite"
      className={clsx(
        "mt-2 rounded-xl border px-3 py-2 text-[11px] leading-snug sm:text-xs",
        preset.srtp === "required"
          ? "border-primary-500/20 bg-primary-500/10 text-surface-200"
          : "border-warning-500/25 bg-warning-500/10 text-warning-100",
      )}
    >
      {preset.notice}
    </p>
  );
}

export function CallEncryptionLabel({ call }: { call: Pick<ActiveCall, "state" | "mediaSecurity"> }) {
  if (call.state !== "connected" && call.state !== "onHold") return null;
  if (call.mediaSecurity === "tlsSrtp") {
    return (
      <span
        role="status"
        title="Signaling and audio are encrypted to your provider. End-to-end encryption is not verified."
        className="inline-flex shrink-0 items-center gap-1 text-[11px] text-success-300"
      >
        <Lock size={12} aria-hidden="true" />
        TLS + SRTP
      </span>
    );
  }
  if (call.mediaSecurity !== "tlsRtp" && call.mediaSecurity !== "udpRtp" && call.mediaSecurity !== "tcpRtp") {
    return <span role="status" className="text-[11px] text-surface-400">Security unknown</span>;
  }
  return (
    <span role="status" className="inline-flex shrink-0 items-center gap-1 text-[11px] text-warning-300">
      <LockOpen size={12} aria-hidden="true" />
      {call.mediaSecurity === "tlsRtp" ? "Audio unencrypted" : "Unencrypted"}
    </span>
  );
}
