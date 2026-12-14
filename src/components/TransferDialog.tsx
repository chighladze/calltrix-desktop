import { ArrowRightLeft, Phone, X } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import type { TransferPayload } from "../types";
import { callApi } from "../utils/api";
import { DialPad } from "./DialPad";

interface Props {
  callId: number;
  onClose: () => void;
}

export function TransferDialog({ callId, onClose }: Props) {
  const [target, setTarget] = useState("");
  const [transferring, setTransferring] = useState(false);
  const [waitingForResult, setWaitingForResult] = useState(false);
  const [error, setError] = useState("");
  const titleId = useId();
  const targetInputId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const targetInputRef = useRef<HTMLInputElement>(null);
  const transferInFlightRef = useRef(false);

  useEffect(() => {
    const previousFocus = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    targetInputRef.current?.focus();
    return () => previousFocus?.focus();
  }, []);

  useEffect(() => {
    if (transferring) {
      dialogRef.current?.focus();
    } else if (error) {
      targetInputRef.current?.focus();
    }
  }, [error, transferring]);

  useEffect(() => {
    if (!transferring) return;
    const timeout = window.setTimeout(() => setWaitingForResult(true), 1500);
    return () => window.clearTimeout(timeout);
  }, [transferring]);

  async function transferTo(targetNumber: string) {
    const normalizedTarget = targetNumber.trim();
    if (!normalizedTarget || transferInFlightRef.current) return;
    transferInFlightRef.current = true;
    setWaitingForResult(false);
    setTransferring(true);
    setError("");
    setTarget(normalizedTarget);
    try {
      const payload: TransferPayload = {
        callId,
        targetNumber: normalizedTarget,
        attended: false,
      };
      await callApi.transfer(payload);
      onClose();
    } catch {
      setError("Could not transfer the call. Check the number and try again.");
      transferInFlightRef.current = false;
      setTransferring(false);
    }
  }

  function handleDialogKeyDown(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      if (!transferInFlightRef.current) onClose();
      return;
    }
    if (event.key !== "Tab") return;

    const focusable = Array.from(
      dialogRef.current?.querySelectorAll<HTMLElement>(
        "button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex='-1'])",
      ) ?? [],
    );
    if (focusable.length === 0) {
      event.preventDefault();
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
    }
  }

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-labelledby={titleId}
      tabIndex={-1}
      onKeyDown={handleDialogKeyDown}
      className="absolute inset-0 z-20 bg-surface-950/95 backdrop-blur-sm flex flex-col animate-fade-in"
    >
      {/* Header */}
      <div className="flex items-center justify-between px-3 py-2 sm:px-4 sm:py-2.5 border-b border-surface-800">
        <div className="flex items-center gap-1.5 sm:gap-2">
          <ArrowRightLeft className="w-3.5 h-3.5 sm:w-4 sm:h-4 text-primary-400" />
          <h3 id={titleId} className="text-xs sm:text-sm font-semibold text-white">Blind Transfer</h3>
        </div>
        <button
          type="button"
          onClick={onClose}
          disabled={transferring}
          aria-label="Close transfer"
          className="p-1 sm:p-1.5 text-surface-400 hover:text-white hover:bg-surface-800 rounded transition-colors disabled:cursor-not-allowed disabled:opacity-40"
        >
          <X className="w-3.5 h-3.5 sm:w-4 sm:h-4" />
        </button>
      </div>

      {/* Target input */}
      <div className="px-3 pt-2 sm:px-4 sm:pt-3">
        <label htmlFor={targetInputId} className="text-[10px] sm:text-xs text-surface-400 font-medium mb-0.5 sm:mb-1 block">
          Transfer to
        </label>
        <input
          ref={targetInputRef}
          id={targetInputId}
          type="text"
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              void transferTo(target);
            }
          }}
          disabled={transferring}
          placeholder="Enter number"
          className="input text-center text-sm sm:text-base tracking-wider py-1.5 sm:py-2"
        />
      </div>

      {/* Dial pad */}
      <div className="flex-1 flex flex-col items-center justify-center px-3 sm:px-4">
        {transferring ? (
          <div role="status" className="max-w-56 text-center text-xs text-surface-300">
            <p>{waitingForResult ? "Waiting for transfer result…" : "Sending transfer request…"}</p>
            {waitingForResult && (
              <p className="mt-2 text-[10px] leading-relaxed text-surface-400">
                This request may take a while to finish.
              </p>
            )}
          </div>
        ) : (
          <DialPad
            onDigit={(digit) => setTarget((prev) => prev + digit)}
          />
        )}
      </div>

      {/* Error */}
      {error && (
        <p role="alert" className="text-[10px] sm:text-xs text-danger-400 text-center px-3 mb-1">{error}</p>
      )}

      {/* Action buttons */}
      <div className="flex gap-2 px-3 pb-3 sm:px-4 sm:pb-4">
        <button
          type="button"
          onClick={onClose}
          disabled={transferring}
          className="flex-1 py-1.5 sm:py-2 rounded-md bg-surface-800 border border-surface-700
                     text-surface-300 text-[10px] sm:text-xs font-medium hover:bg-surface-700 transition-colors
                     disabled:cursor-not-allowed disabled:opacity-40"
        >
          Cancel
        </button>
        <button
          type="button"
          onClick={() => {
            void transferTo(target);
          }}
          disabled={!target.trim() || transferring}
          className="flex-1 flex items-center justify-center gap-1.5 py-1.5 sm:py-2 rounded-md
                     bg-primary-600 hover:bg-primary-500 text-white text-[10px] sm:text-xs font-medium
                     transition-colors disabled:opacity-40"
        >
          <Phone className="w-3 h-3 sm:w-3.5 sm:h-3.5" />
          {transferring ? "Working…" : "Transfer"}
        </button>
      </div>
    </div>
  );
}
