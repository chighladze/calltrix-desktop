import { clsx } from "clsx";
import {
  Fragment,
  useState,
  type KeyboardEventHandler,
  type Ref,
} from "react";
import {
  limitDialTarget,
  MAX_DIAL_TARGET_CHARACTERS,
  shouldUseNativeTailEditor,
} from "../utils/dialTarget";

interface Props {
  value: string;
  onChange: (value: string) => void;
  inputRef?: Ref<HTMLInputElement>;
  id?: string;
  ariaLabel?: string;
  placeholder?: string;
  disabled?: boolean;
  onKeyDown?: KeyboardEventHandler<HTMLInputElement>;
}

interface Selection {
  start: number;
  end: number;
}

function getDialInputDensity(length: number) {
  if (length <= 10) {
    return {
      name: "regular",
      textClass: "text-[26px]",
      trackingClass: "tracking-widest",
      digitWidthClass: "min-w-[0.68em]",
      showTail: false,
    } as const;
  }
  if (length <= 14) {
    return {
      name: "medium",
      textClass: "text-[21px]",
      trackingClass: "tracking-[0.04em]",
      digitWidthClass: "min-w-[0.58em]",
      showTail: false,
    } as const;
  }
  if (length <= 16) {
    return {
      name: "compact",
      textClass: "text-[18px]",
      trackingClass: "tracking-[0.02em]",
      digitWidthClass: "min-w-[0.56em]",
      showTail: false,
    } as const;
  }
  return {
    name: "tail",
    textClass: "text-[17px]",
    trackingClass: "tracking-normal",
    digitWidthClass: "min-w-[0.54em]",
    showTail: true,
  } as const;
}

export function AnimatedDialInput({
  value,
  onChange,
  inputRef,
  id,
  ariaLabel = "Phone number",
  placeholder = "Enter number",
  disabled = false,
  onKeyDown,
}: Props) {
  const boundedValue = limitDialTarget(value);
  const [focused, setFocused] = useState(false);
  const [selection, setSelection] = useState<Selection>({
    start: boundedValue.length,
    end: boundedValue.length,
  });
  const characters = Array.from(boundedValue);
  const selectionStart = Math.min(selection.start, characters.length);
  const selectionEnd = Math.min(selection.end, characters.length);
  const showCaret = focused && selectionStart === selectionEnd;
  const density = getDialInputDensity(characters.length);
  const useNativeTailEditor = shouldUseNativeTailEditor(
    focused,
    selectionStart,
    selectionEnd,
    characters.length,
  );

  const syncSelection = (input: HTMLInputElement) => {
    const end = input.value.length;
    setSelection({
      start: input.selectionStart ?? end,
      end: input.selectionEnd ?? end,
    });
  };

  return (
    <div
      className={clsx(
        "group relative h-12 w-full overflow-hidden rounded-2xl border",
        "border-white/5 bg-white/[0.03] shadow-[inset_0_1px_0_rgba(255,255,255,0.025)]",
        "transition-all duration-300",
        "focus-within:border-primary-400/35 focus-within:bg-primary-500/[0.06]",
        "focus-within:shadow-[0_0_0_1px_rgb(var(--color-primary-400)/0.12),0_12px_32px_-20px_rgb(var(--color-primary-500)/0.75)]",
        disabled && "opacity-60",
      )}
    >
      <input
        ref={inputRef}
        id={id}
        type="text"
        inputMode="tel"
        autoComplete="off"
        spellCheck={false}
        maxLength={MAX_DIAL_TARGET_CHARACTERS}
        value={boundedValue}
        disabled={disabled}
        onKeyDown={onKeyDown}
        onChange={(event) => {
          syncSelection(event.currentTarget);
          onChange(limitDialTarget(event.currentTarget.value));
        }}
        onFocus={(event) => {
          setFocused(true);
          syncSelection(event.currentTarget);
        }}
        onBlur={() => setFocused(false)}
        onSelect={(event) => syncSelection(event.currentTarget)}
        aria-label={ariaLabel}
        className={clsx(
          "absolute inset-0 z-10 h-full w-full border-none bg-transparent px-10 outline-none ring-0 focus:outline-none focus:ring-0",
          density.textClass,
          density.trackingClass,
          useNativeTailEditor
            ? "overflow-x-auto text-left font-medium text-white caret-primary-300 selection:bg-primary-400/30 selection:text-primary-100"
            : clsx(
                "text-transparent caret-transparent selection:bg-transparent",
                density.showTail ? "text-right" : "text-center",
              ),
        )}
      />

      <div
        aria-hidden="true"
        className={clsx(
          "pointer-events-none absolute inset-0 flex items-center px-10",
          useNativeTailEditor && "invisible",
        )}
      >
        {characters.length === 0 ? (
          <span className="w-full text-center text-[26px] font-light tracking-widest text-white/20">
            {placeholder}
          </span>
        ) : (
          <div
            data-dial-input-density={density.name}
            data-overflow-mode={density.showTail ? "tail" : "fit"}
            className={clsx(
              "flex h-full w-full min-w-0 items-center overflow-hidden",
              density.showTail ? "justify-end" : "justify-center",
            )}
          >
            <span
              className={clsx(
                "flex shrink-0 items-center whitespace-nowrap font-medium leading-none text-white",
                density.textClass,
                density.trackingClass,
              )}
            >
              {showCaret && selectionStart === 0 && <DialInputCaret />}
              {characters.map((character, index) => {
                const selected = index >= selectionStart && index < selectionEnd;
                return (
                  <Fragment key={`${index}-${character}`}>
                    <span
                      className={clsx(
                        "dial-digit-enter inline-block rounded-sm text-center tabular-nums",
                        density.digitWidthClass,
                        selected && "bg-primary-400/30 text-primary-100",
                      )}
                    >
                      {character === " " ? "\u00A0" : character}
                    </span>
                    {showCaret && selectionStart === index + 1 && <DialInputCaret />}
                  </Fragment>
                );
              })}
            </span>
          </div>
        )}
      </div>
    </div>
  );
}

function DialInputCaret() {
  return (
    <span className="dial-input-caret -ml-0.5 mr-0.5 inline-block h-7 w-px shrink-0 rounded-full bg-primary-300" />
  );
}
