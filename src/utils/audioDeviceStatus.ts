import type { ActiveAudioDevice, CallMediaIssue } from "../types";

export function audioDeviceStatus(device: ActiveAudioDevice | undefined, available: boolean | undefined): string {
  if (!device) return "Unknown";
  if (device.switchPending) return "Waiting for audio from the selected device";
  if (available === false) return "Unavailable — reconnect or choose another device";
  return device.activeName || (device.followsDefault ? "System default" : "Selected device");
}

export const AUDIO_ISSUE_LABELS: Record<CallMediaIssue, string> = {
  noIncomingRtp: "No incoming audio packets",
  noOutgoingRtp: "No outgoing audio packets",
  microphoneCapture: "Microphone capture is interrupted",
  playbackStalled: "Audio playback is interrupted",
  inputBuffer: "Microphone audio is not arriving regularly",
  outputBuffer: "Playback audio is not arriving regularly",
  networkLoss: "Audio packets are missing or late",
  sendError: "Audio packets could not be sent",
  receiveContract: "Incoming audio format does not match the call",
  inputDevice: "Microphone is unavailable",
  outputDevice: "Speaker device is unavailable",
};
export function audioQualityIssueLabels(issues: readonly string[] = []): string[] {
  const known = issues.filter((code): code is CallMediaIssue => Object.prototype.hasOwnProperty.call(AUDIO_ISSUE_LABELS, code));
  return [...new Set(known.map(code => AUDIO_ISSUE_LABELS[code]))].slice(0, 8);
}
