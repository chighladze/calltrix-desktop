import { clsx } from "clsx";
import { useState } from "react";
import { useCallStore } from "../store";
import { useAppStore } from "../store/appStore";
import { callApi } from "../utils/api";
import { playDtmfClick } from "../utils/callSounds";
import { shouldSubmitCallFromKey } from "../utils/callSubmitKey";
import { isWindowsAlphaDtmfMethodSupported } from "../utils/productCapabilities";

const keys = [
  { digit: "1", sub: "" },
  { digit: "2", sub: "ABC" },
  { digit: "3", sub: "DEF" },
  { digit: "4", sub: "GHI" },
  { digit: "5", sub: "JKL" },
  { digit: "6", sub: "MNO" },
  { digit: "7", sub: "PQRS" },
  { digit: "8", sub: "TUV" },
  { digit: "9", sub: "WXYZ" },
  { digit: "*", sub: "" },
  { digit: "0", sub: "+" },
  { digit: "#", sub: "" },
] as const;

interface DialPadProps {
  /** If provided, DTMF tones are sent to this call instead of appending to dial input */
  callId?: number;
  /** External digit handler (e.g., for transfer dialog) */
  onDigit?: (digit: string) => void;
  /** Starts the Dialer's primary outgoing-call action when Enter is pressed. */
  onSubmit?: () => void;
  flexible?: boolean;
}

export function DialPad({ callId, onDigit, onSubmit, flexible = false }: DialPadProps) {
  const appendDialDigit = useCallStore((s) => s.appendDialDigit);
  const settings = useAppStore((s) => s.settings);
  const [dtmfError, setDtmfError] = useState<string | null>(null);
  const unsupportedInCallDtmf =
    callId != null &&
    settings != null &&
    !isWindowsAlphaDtmfMethodSupported(settings.dtmfMethod);

  const handlePress = async (digit: string) => {
    if (onDigit) {
      // External handler (e.g., transfer dialog)
      onDigit(digit);
    } else if (callId != null) {
      if (unsupportedInCallDtmf) {
        setDtmfError(
          "This call uses a legacy DTMF method. Select Auto or SIP INFO in Settings → Calls.",
        );
        return;
      }
      try {
        await callApi.sendDtmf({ callId, digits: digit });
        setDtmfError(null);
      } catch {
        setDtmfError("The DTMF signal could not be sent. Check the call and DTMF settings.");
        return;
      }
    } else {
      appendDialDigit(digit);
    }

    if (settings?.enableSounds !== false && settings?.localDtmf !== false) {
      playDtmfClick(digit);
    }
  };

  const digitSize = "text-2xl";
  const subSize = "text-[9px] tracking-widest uppercase opacity-60 font-medium";
  const gridMax = flexible ? "w-full min-h-[208px] self-stretch flex flex-col" : "max-w-[280px] w-full";
  const gapSize = "gap-1.5";

  return (
    <div className={clsx("mx-auto", gridMax)}>
      {unsupportedInCallDtmf && (
        <p className="mb-2 text-center text-[11px] leading-snug text-warning-300">
          DTMF is disabled until Auto or SIP INFO is selected in Settings → Calls.
        </p>
      )}
      <div className={clsx("grid grid-cols-3", gapSize, flexible && "min-h-0 flex-1 grid-rows-4")}>
        {keys.map(({ digit, sub }) => (
          <button
            key={digit}
            type="button"
            onKeyDown={(event) => {
              if (onSubmit && event.key === "Enter") {
                event.preventDefault();
                if (shouldSubmitCallFromKey({
                  key: event.key,
                  repeat: event.repeat,
                  isComposing: event.nativeEvent.isComposing,
                })) {
                  onSubmit();
                }
              }
            }}
            onClick={() => void handlePress(digit)}
            disabled={unsupportedInCallDtmf}
            aria-label={callId != null ? `DTMF ${digit}` : `Dial ${digit}`}
            className={clsx(
              "flex flex-col items-center justify-center relative",
              "w-full min-h-11 py-1 rounded-xl",
              !flexible && "h-12",
              "bg-white/5 hover:bg-white/10 active:bg-white/20",
              "border border-white/5 hover:border-white/10 backdrop-blur-md",
              "transition-all duration-200 ease-out shadow-[0_4px_24px_-8px_rgba(0,0,0,0.5)]",
              "select-none cursor-pointer",
              "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary-300/80",
              "active:scale-95 disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-white/5",
            )}
          >
            <span
              className={clsx(
                digitSize,
                "text-white leading-none",
                digit === "*" && "translate-y-[1px]",
                !sub && "mb-0",
              )}
            >
              {digit}
            </span>
            {sub ? (
              <span className={clsx(subSize, "font-medium text-surface-500 tracking-wider")}>
                {sub}
              </span>
            ) : (
              <span className={clsx(subSize, "invisible")}>-</span>
            )}
          </button>
        ))}
      </div>
      <span className="sr-only" aria-live="polite" aria-atomic="true">
        {dtmfError}
      </span>
      {dtmfError && (
        <p className="mt-2 text-center text-[11px] text-danger-400">
          {dtmfError}
        </p>
      )}
    </div>
  );
}
