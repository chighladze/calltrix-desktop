import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import {
  MAX_DIAL_TARGET_CHARACTERS,
  shouldUseNativeTailEditor,
} from "../utils/dialTarget";
import { AnimatedDialInput } from "./AnimatedDialInput";

describe("AnimatedDialInput", () => {
  it("keeps a real editable input and renders entered characters separately", () => {
    const markup = renderToStaticMarkup(
      createElement(AnimatedDialInput, { value: "12#", onChange: () => undefined }),
    );

    expect(markup).toContain('aria-label="Phone number"');
    expect(markup).toContain('value="12#"');
    expect(markup.match(/dial-digit-enter/g)).toHaveLength(3);
    expect(markup).not.toContain("Enter number");
  });

  it("shows the dial prompt while empty", () => {
    const markup = renderToStaticMarkup(
      createElement(AnimatedDialInput, { value: "", onChange: () => undefined }),
    );

    expect(markup).toContain("Enter number");
    expect(markup).not.toContain("dial-digit-enter");
  });

  it("compacts and tail-aligns long numbers before the backspace area", () => {
    const compactMarkup = renderToStaticMarkup(
      createElement(AnimatedDialInput, {
        value: "8555222554455888",
        onChange: () => undefined,
      }),
    );
    const tailMarkup = renderToStaticMarkup(
      createElement(AnimatedDialInput, {
        value: "12345678901234567",
        onChange: () => undefined,
      }),
    );

    expect(compactMarkup).toContain('data-dial-input-density="compact"');
    expect(compactMarkup).toContain('data-overflow-mode="fit"');
    expect(compactMarkup).toContain("overflow-hidden");
    expect(tailMarkup).toContain('data-overflow-mode="tail"');
    expect(tailMarkup).toContain("justify-end");
    expect(tailMarkup.match(/dial-digit-enter/g)).toHaveLength(17);
  });

  it("defensively bounds oversized values before rendering character nodes", () => {
    const markup = renderToStaticMarkup(
      createElement(AnimatedDialInput, {
        value: "1".repeat(MAX_DIAL_TARGET_CHARACTERS + 500),
        onChange: () => undefined,
      }),
    );

    expect(markup).toContain(`maxLength="${MAX_DIAL_TARGET_CHARACTERS}"`);
    expect(markup.match(/dial-digit-enter/g)).toHaveLength(
      MAX_DIAL_TARGET_CHARACTERS,
    );
  });

  it("uses the native editor when a long value is edited away from its tail", () => {
    expect(shouldUseNativeTailEditor(true, 2, 2, 20)).toBe(true);
    expect(shouldUseNativeTailEditor(true, 20, 20, 20)).toBe(false);
    expect(shouldUseNativeTailEditor(false, 2, 2, 20)).toBe(false);
  });
});
