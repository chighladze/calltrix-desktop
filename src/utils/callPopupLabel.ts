export const INCOMING_CALL_POPUP_LABEL_PREFIX = "incoming-call-";

export function getIncomingCallIdForPopupLabel(label: string): number | null {
  if (!label.startsWith(INCOMING_CALL_POPUP_LABEL_PREFIX)) return null;
  const rawCallId = label.slice(INCOMING_CALL_POPUP_LABEL_PREFIX.length);
  if (!/^[1-9]\d{0,9}$/.test(rawCallId)) return null;
  const callId = Number(rawCallId);
  return callId <= 0xffff_ffff ? callId : null;
}
