import type { ActiveCall } from "../types";

export interface ActiveCallSnapshotRequest {
  sequence: number;
  startedRevision: number;
}

export interface ActiveCallReconciliationInput {
  currentCalls: ActiveCall[];
  snapshotCalls: ActiveCall[];
  currentRevision: number;
  pendingControls: Readonly<Record<string, boolean>>;
  request: ActiveCallSnapshotRequest;
  lastAppliedSequence: number;
}

export interface ActiveCallReconciliationResult {
  applied: boolean;
  activeCalls: ActiveCall[];
  removedCallIds: number[];
  lastAppliedSequence: number;
}

function mergePendingControls(
  backendCall: ActiveCall,
  currentCall: ActiveCall | undefined,
  pendingControls: Readonly<Record<string, boolean>>,
): ActiveCall {
  if (!currentCall) return backendCall;

  const mutePending = pendingControls[`${backendCall.callId}:mute`] === true;
  const holdPending = pendingControls[`${backendCall.callId}:hold`] === true;

  return {
    ...backendCall,
    ...((backendCall.remoteMediaStarted || currentCall.remoteMediaStarted) ? { remoteMediaStarted: true } : {}),
    ...(mutePending ? { isMuted: currentCall.isMuted } : {}),
    ...(holdPending
      ? { isOnHold: currentCall.isOnHold, state: currentCall.state }
      : {}),
  };
}

/**
 * Reconciles one backend snapshot without allowing an older response to undo
 * call events or local mutations observed after the request started.
 */
export function reconcileActiveCallSnapshot({
  currentCalls,
  snapshotCalls,
  currentRevision,
  pendingControls,
  request,
  lastAppliedSequence,
}: ActiveCallReconciliationInput): ActiveCallReconciliationResult {
  if (
    request.sequence <= lastAppliedSequence ||
    currentRevision !== request.startedRevision
  ) {
    return {
      applied: false,
      activeCalls: currentCalls,
      removedCallIds: [],
      lastAppliedSequence,
    };
  }

  const snapshotById = new Map<number, ActiveCall>();
  for (const call of snapshotCalls) {
    if (call.state !== "disconnected") snapshotById.set(call.callId, call);
  }

  const activeCalls = currentCalls
    .filter((currentCall) => snapshotById.has(currentCall.callId))
    .map((currentCall) =>
      mergePendingControls(
        snapshotById.get(currentCall.callId)!,
        currentCall,
        pendingControls,
      ),
    );
  const knownIds = new Set(currentCalls.map((call) => call.callId));
  const discoveredCalls = [...snapshotById.values()]
    .filter((backendCall) => !knownIds.has(backendCall.callId))
    .sort((left, right) => {
      const leftStartedAt = Date.parse(left.startedAt ?? "");
      const rightStartedAt = Date.parse(right.startedAt ?? "");
      const normalizedLeft = Number.isFinite(leftStartedAt) ? leftStartedAt : Number.MAX_SAFE_INTEGER;
      const normalizedRight = Number.isFinite(rightStartedAt) ? rightStartedAt : Number.MAX_SAFE_INTEGER;
      return normalizedLeft - normalizedRight || left.callId - right.callId;
    });
  activeCalls.push(...discoveredCalls);

  const activeIds = new Set(activeCalls.map((call) => call.callId));

  return {
    applied: true,
    activeCalls,
    removedCallIds: currentCalls
      .filter((call) => !activeIds.has(call.callId))
      .map((call) => call.callId),
    lastAppliedSequence: request.sequence,
  };
}
