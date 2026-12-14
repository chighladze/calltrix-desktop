import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { getWheelAdjustedVolume } from "../utils/audioVolume";
import { AudioVolumeRail } from "./AudioVolumeRail";

describe("audio volume wheel adjustment", () => {
  it("moves by one ten-percent level and respects the volume bounds", () => {
    expect(getWheelAdjustedVolume(50, -100)).toBe(60);
    expect(getWheelAdjustedVolume(50, 100)).toBe(40);
    expect(getWheelAdjustedVolume(42, -100)).toBe(50);
    expect(getWheelAdjustedVolume(42, 100)).toBe(40);
    expect(getWheelAdjustedVolume(100, -100)).toBe(100);
    expect(getWheelAdjustedVolume(0, 100)).toBe(0);
  });

  it("ignores zero and invalid wheel movement", () => {
    expect(getWheelAdjustedVolume(42, 0)).toBe(42);
    expect(getWheelAdjustedVolume(42, Number.NaN)).toBe(42);
  });
});

describe("AudioVolumeRail", () => {
  it("renders an accessible bottom-to-top ten-level range", () => {
    const markup = renderToStaticMarkup(
      createElement(AudioVolumeRail, {
        ariaLabel: "Microphone volume",
        ariaValueText: "70 percent, recommended",
        onChange: vi.fn(),
        title: "Recommended microphone level",
        tone: "recommended",
        value: 70,
      }),
    );

    expect(markup).toContain('type="range"');
    expect(markup).toContain('aria-label="Microphone volume"');
    expect(markup).toContain('aria-orientation="vertical"');
    expect(markup).toContain('aria-valuetext="70 percent, recommended"');
    expect(markup).toContain('step="10"');
    expect(markup).toContain("writing-mode:vertical-lr");
    expect(markup).toContain("direction:rtl");
    expect(markup).toContain("bg-success-500/70");
    expect(markup).toContain("group relative h-12 w-4");
    expect(markup).toContain("h-12");
    expect(markup).toContain("w-2 -translate-x-1/2");
    expect(markup).toContain("opacity-0");
    expect(markup).toContain("cursor-pointer");
    expect(markup.match(/data-volume-level=/g)).toHaveLength(10);
    expect(markup.match(/data-active="true"/g)).toHaveLength(7);
    expect(markup).not.toContain("h-[66px]");
    expect(markup).not.toContain("cursor-ns-resize");
  });

  it("bounds non-finite and out-of-range visual values", () => {
    const maximumMarkup = renderToStaticMarkup(
      createElement(AudioVolumeRail, {
        ariaLabel: "Speaker volume",
        onChange: vi.fn(),
        title: "Speaker volume",
        tone: "speaker",
        value: 140,
      }),
    );
    const invalidMarkup = renderToStaticMarkup(
      createElement(AudioVolumeRail, {
        ariaLabel: "Speaker volume",
        onChange: vi.fn(),
        title: "Speaker volume",
        tone: "speaker",
        value: Number.NaN,
      }),
    );

    expect(maximumMarkup).toContain('value="100"');
    expect(maximumMarkup.match(/data-active="true"/g)).toHaveLength(10);
    expect(invalidMarkup).toContain('value="0"');
    expect(invalidMarkup.match(/data-active="false"/g)).toHaveLength(10);
  });
});
