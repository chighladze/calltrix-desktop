import { LockOpen } from "lucide-react";
import { ALPHA_NETWORK_NOTICE, WINDOWS_ALPHA_CAPABILITIES } from "../utils/productCapabilities";

export function AlphaNetworkNotice({ id }: { id?: string }) {
  return (
    <p
      id={id}
      role="note"
      className="rounded-xl border border-warning-500/25 bg-warning-500/10 px-3 py-2 text-[11px] leading-snug text-warning-100 sm:text-xs"
    >
      {ALPHA_NETWORK_NOTICE} This alpha uses plain UDP SIP signaling and unencrypted RTP audio.
    </p>
  );
}

export function CallEncryptionLabel() {
  if (WINDOWS_ALPHA_CAPABILITIES.srtp) return null;

  return (
    <span className="inline-flex shrink-0 items-center gap-1 text-[11px] text-warning-300">
      <LockOpen size={12} aria-hidden="true" />
      Unencrypted
    </span>
  );
}
