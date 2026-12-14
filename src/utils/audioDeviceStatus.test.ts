import { describe, expect, it } from "vitest";
import { audioDeviceStatus, audioQualityIssueLabels } from "./audioDeviceStatus";

describe("local audio device status", () => {
  it("does not report an opened stream active before callbacks arrive", () => {
    expect(audioDeviceStatus({ activeName: "Synthetic headset", switchPending: true, followsDefault: false }, false)).toBe("Waiting for audio from the selected device");
    expect(audioDeviceStatus({ activeName: "Synthetic headset", switchPending: false, followsDefault: false }, true)).toBe("Synthetic headset");
  });
  it("uses only known local issue labels", () => {
    expect(audioQualityIssueLabels(["inputDevice", "inputDevice", "private driver text", "__proto__"])).toEqual(["Microphone is unavailable"]);
  });
});
