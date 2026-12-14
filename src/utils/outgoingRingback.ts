import type { ActiveCall } from "../types";

type RingbackCall = Pick<ActiveCall, "callId" | "direction" | "state">;

function isWaitingForRemoteAnswer(call: RingbackCall): boolean {
  return call.direction === "outgoing" &&
    (call.state === "ringing" || call.state === "early");
}

export class OutgoingRingbackController {
  private waitingCallIds = new Set<number>();
  private readonly remoteMediaCallIds = new Set<number>();
  private playing = false;
  private playbackAllowed = true;
  private previousLiveCallIds = new Set<number>();

  constructor(
    private readonly startPlayback: () => void,
    private readonly stopPlayback: () => void,
  ) {}

  updateCall(call: RingbackCall) {
    if (
      isWaitingForRemoteAnswer(call) &&
      !this.remoteMediaCallIds.has(call.callId)
    ) {
      this.waitingCallIds.add(call.callId);
    } else {
      this.waitingCallIds.delete(call.callId);
    }
    this.syncPlayback();
  }

  syncCalls(calls: RingbackCall[]) {
    const liveCallIds = new Set(calls.map((call) => call.callId));
    for (const callId of this.remoteMediaCallIds) {
      if (this.previousLiveCallIds.has(callId) && !liveCallIds.has(callId)) {
        this.remoteMediaCallIds.delete(callId);
      }
    }

    this.previousLiveCallIds = liveCallIds;
    this.waitingCallIds = new Set(
      calls
        .filter(
          (call) =>
            isWaitingForRemoteAnswer(call) &&
            !this.remoteMediaCallIds.has(call.callId),
        )
        .map((call) => call.callId),
    );
    this.syncPlayback();
  }

  markRemoteMediaStarted(callId: number) {
    this.remoteMediaCallIds.add(callId);
    if (this.remoteMediaCallIds.size > 128) this.remoteMediaCallIds.delete(this.remoteMediaCallIds.values().next().value!);
    this.waitingCallIds.delete(callId);
    this.syncPlayback();
  }

  clearCall(callId: number) {
    this.waitingCallIds.delete(callId);
    this.remoteMediaCallIds.delete(callId);
    this.syncPlayback();
  }

  reset() {
    this.waitingCallIds.clear();
    this.remoteMediaCallIds.clear();
    this.previousLiveCallIds.clear();
    this.syncPlayback();
  }

  setPlaybackAllowed(allowed: boolean) {
    this.playbackAllowed = allowed;
    this.syncPlayback();
  }

  private syncPlayback() {
    const shouldPlay = this.playbackAllowed && this.waitingCallIds.size > 0;
    if (shouldPlay === this.playing) return;

    this.playing = shouldPlay;
    if (shouldPlay) {
      this.startPlayback();
    } else {
      this.stopPlayback();
    }
  }
}
