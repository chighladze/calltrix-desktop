/**
 * Call sound effects using Web Audio API.
 *
 * Generates tones for:
 * - Ringback (outgoing ringing: 425Hz, 1s on / 4s off — European standard)
 * - Incoming ring (dual-tone, repeating)
 * - Busy tone (425Hz, 0.5s on / 0.5s off)
 * - Disconnect beep (short 480Hz beep)
 * - DTMF key press click
 */

let audioCtx: AudioContext | null = null;

type SoundSlot = "incoming" | "ringback" | "busy" | "connect" | "disconnect" | "dtmf";

let activeLoopAudio: HTMLAudioElement | null = null;
let activeLoopSlot: SoundSlot | null = null;
const activeOneShots = new Set<HTMLAudioElement>();
let loopPlayToken = 0;

function soundUrl(slot: SoundSlot): string {
  return `/sounds/${slot}.mp3`;
}

function stopLoopAudio(slot?: SoundSlot) {
  if (slot !== undefined && activeLoopSlot !== slot) return;
  activeLoopSlot = null;
  loopPlayToken += 1;
  if (!activeLoopAudio) return;
  activeLoopAudio.pause();
  activeLoopAudio.currentTime = 0;
  activeLoopAudio.src = "";
  activeLoopAudio = null;
}

function stopOneShots() {
  for (const audio of activeOneShots) {
    audio.pause();
    audio.currentTime = 0;
    audio.src = "";
  }
  activeOneShots.clear();
}

function playLoopFromFile(slot: SoundSlot, volume: number, onFallback: () => void) {
  stopLoopAudio();
  activeLoopSlot = slot;

  const token = ++loopPlayToken;
  const audio = new Audio(soundUrl(slot));
  audio.loop = true;
  audio.preload = "auto";
  audio.volume = Math.max(0, Math.min(1, volume));

  void audio.play().then(() => {
    if (token !== loopPlayToken) {
      audio.pause();
      audio.currentTime = 0;
      audio.src = "";
      return;
    }
    activeLoopAudio = audio;
  }).catch(() => {
    if (token !== loopPlayToken) return;
    onFallback();
  });
}

function playOneShotFromFile(slot: SoundSlot, volume: number, onFallback: () => void) {
  const audio = new Audio(soundUrl(slot));
  audio.preload = "auto";
  audio.volume = Math.max(0, Math.min(1, volume));

  activeOneShots.add(audio);

  let handled = false;
  const cleanup = () => {
    activeOneShots.delete(audio);
    audio.src = "";
  };
  const fallback = () => {
    if (handled) return;
    handled = true;
    cleanup();
    onFallback();
  };

  audio.addEventListener("error", fallback, { once: true });

  void audio.play().then(() => {
    if (handled) return;
    handled = true;
    audio.addEventListener("ended", cleanup, { once: true });
  }).catch(() => {
    fallback();
  });
}

function getCtx(): AudioContext {
  if (!audioCtx) {
    audioCtx = new AudioContext();
  }
  if (audioCtx.state === "suspended") {
    audioCtx.resume();
  }
  return audioCtx;
}

// ─── Active tone handles (for stopping) ───────────────────

let ringbackInterval: ReturnType<typeof setInterval> | null = null;
let incomingRingInterval: ReturnType<typeof setInterval> | null = null;
let busyInterval: ReturnType<typeof setInterval> | null = null;
let activeOsc: OscillatorNode | null = null;

function stopOsc() {
  if (activeOsc) {
    try { activeOsc.stop(); } catch { /* already stopped */ }
    activeOsc = null;
  }
}

// ─── Ringback Tone (outgoing ringing) ─────────────────────
// European: 425Hz, 1s on, 4s off

function playRingbackBurst() {
  const ctx = getCtx();
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = "sine";
  osc.frequency.value = 425;
  gain.gain.value = 0.15;
  osc.connect(gain);
  gain.connect(ctx.destination);
  osc.start();
  // Fade out
  gain.gain.setValueAtTime(0.15, ctx.currentTime + 0.9);
  gain.gain.linearRampToValueAtTime(0, ctx.currentTime + 1.0);
  osc.stop(ctx.currentTime + 1.05);
}

export function startRingback() {
  stopAllSounds();
  playLoopFromFile("ringback", 0.5, () => {
    playRingbackBurst();
    ringbackInterval = setInterval(playRingbackBurst, 5000);
  });
}

export function stopRingback() {
  if (ringbackInterval) {
    clearInterval(ringbackInterval);
    ringbackInterval = null;
  }
  stopLoopAudio("ringback");
}

// ─── Incoming Ring ────────────────────────────────────────
// Dual tone: 440Hz + 480Hz, 2s on, 4s off

function playRingBurst(volume: number) {
  const ctx = getCtx();
  
  // Carrier oscillator
  const osc1 = ctx.createOscillator();
  const osc2 = ctx.createOscillator();
  
  // LFO for the "trill" effect (AM modulation)
  const lfo = ctx.createOscillator();
  const lfoGain = ctx.createGain();
  
  const masterGain = ctx.createGain();

  // Frequencies for European/UK style ring 
  // (e.g. 400Hz + 450Hz modulated at 25Hz)
  osc1.type = "sine";
  osc1.frequency.value = 400;
  
  osc2.type = "sine";
  osc2.frequency.value = 450;
  
  lfo.type = "square";
  lfo.frequency.value = 25; // 25 times per second trill
  
  // LFO modulates the master gain
  lfoGain.gain.value = volume; // Peak volume
  lfo.connect(lfoGain.gain); // Modulate gain
  
  masterGain.gain.value = 0; // Starts at 0, controlled by LFO
  
  osc1.connect(masterGain);
  osc2.connect(masterGain);
  
  masterGain.connect(ctx.destination);
  
  lfo.start();
  osc1.start();
  osc2.start();
  
  // 1.5 second ring burst (modern phone pattern: 1.5s on, 3s off)
  masterGain.gain.setValueAtTime(0.001, ctx.currentTime);
  masterGain.gain.linearRampToValueAtTime(volume, ctx.currentTime + 0.05); // quick fade in
  masterGain.gain.setValueAtTime(volume, ctx.currentTime + 1.4);
  masterGain.gain.linearRampToValueAtTime(0.001, ctx.currentTime + 1.5);
  
  lfo.stop(ctx.currentTime + 1.55);
  osc1.stop(ctx.currentTime + 1.55);
  osc2.stop(ctx.currentTime + 1.55);
}

/**
 * Start incoming ring tone.
 * @param volumeSetting Volume from settings. Supports 0..1 (current) and 0..100 (legacy).
 */
export function startIncomingRing(volumeSetting?: number) {
  stopAllSounds();
  const raw = volumeSetting ?? 1;
  const normalized = raw <= 1
    ? Math.max(0, Math.min(1, raw))
    : Math.max(0, Math.min(100, raw)) / 100;
  const synthVol = normalized * 0.3;

  playLoopFromFile("incoming", normalized, () => {
    playRingBurst(synthVol);
    incomingRingInterval = setInterval(() => playRingBurst(synthVol), 6000);
  });
}

export function stopIncomingRing() {
  if (incomingRingInterval) {
    clearInterval(incomingRingInterval);
    incomingRingInterval = null;
  }
  stopLoopAudio("incoming");
}

// ─── Busy Tone ────────────────────────────────────────────
// 425Hz, 0.5s on / 0.5s off

function playBusyBurst() {
  const ctx = getCtx();
  const osc = ctx.createOscillator();
  const gain = ctx.createGain();
  osc.type = "sine";
  osc.frequency.value = 425;
  gain.gain.value = 0.15;
  osc.connect(gain);
  gain.connect(ctx.destination);
  osc.start();
  gain.gain.setValueAtTime(0.15, ctx.currentTime + 0.4);
  gain.gain.linearRampToValueAtTime(0, ctx.currentTime + 0.5);
  osc.stop(ctx.currentTime + 0.55);
}

export function startBusyTone() {
  stopAllSounds();
  playLoopFromFile("busy", 0.5, () => {
    playBusyBurst();
    busyInterval = setInterval(playBusyBurst, 1000);
  });
}

export function stopBusyTone() {
  if (busyInterval) {
    clearInterval(busyInterval);
    busyInterval = null;
  }
  stopLoopAudio("busy");
}

// ─── Disconnect Beep ──────────────────────────────────────
// Short 480Hz beep + 620Hz (like a "call ended" notification)

export function playDisconnectBeep() {
  playOneShotFromFile("disconnect", 0.7, () => {
    const ctx = getCtx();
    const osc1 = ctx.createOscillator();
    const osc2 = ctx.createOscillator();
    const gain = ctx.createGain();
    osc1.type = "sine";
    osc1.frequency.value = 480;
    osc2.type = "sine";
    osc2.frequency.value = 620;
    gain.gain.value = 0.15;
    osc1.connect(gain);
    osc2.connect(gain);
    gain.connect(ctx.destination);
    osc1.start();
    osc2.start();
    gain.gain.setValueAtTime(0.15, ctx.currentTime + 0.2);
    gain.gain.linearRampToValueAtTime(0, ctx.currentTime + 0.3);
    osc1.stop(ctx.currentTime + 0.35);
    osc2.stop(ctx.currentTime + 0.35);
  });
}

// ─── Connect Beep ─────────────────────────────────────────
// Short pleasant beep when call connects (950Hz, 0.1s)

export function playConnectBeep() {
  playOneShotFromFile("connect", 0.7, () => {
    const ctx = getCtx();
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = "sine";
    osc.frequency.value = 950;
    gain.gain.value = 0.1;
    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start();
    gain.gain.setValueAtTime(0.1, ctx.currentTime + 0.08);
    gain.gain.linearRampToValueAtTime(0, ctx.currentTime + 0.15);
    osc.stop(ctx.currentTime + 0.2);
  });
}

// ─── DTMF Click ───────────────────────────────────────────

const DTMF_FREQUENCIES: Record<string, readonly [number, number]> = {
  "1": [697, 1209], "2": [697, 1336], "3": [697, 1477],
  "4": [770, 1209], "5": [770, 1336], "6": [770, 1477],
  "7": [852, 1209], "8": [852, 1336], "9": [852, 1477],
  "*": [941, 1209], "0": [941, 1336], "#": [941, 1477],
};
export function dtmfFrequencies(digit: string): readonly [number, number] | null {
  return DTMF_FREQUENCIES[digit] ?? null;
}
// Local feedback only; SIP signaling remains a separate operation.
export function playDtmfClick(digit = "5") {
  const frequencies = dtmfFrequencies(digit);
  if (!frequencies) return;
  try {
    const ctx = getCtx();
    const gain = ctx.createGain();
    gain.gain.setValueAtTime(0.06, ctx.currentTime);
    gain.gain.linearRampToValueAtTime(0, ctx.currentTime + 0.09);
    gain.connect(ctx.destination);
    for (const frequency of frequencies) {
      const oscillator = ctx.createOscillator();
      oscillator.frequency.value = frequency;
      oscillator.connect(gain);
      oscillator.onended = () => oscillator.disconnect();
      oscillator.start();
      oscillator.stop(ctx.currentTime + 0.1);
    }
    setTimeout(() => gain.disconnect(), 150);
  } catch { /* Feedback must never fail a dial action. */ }
}

export function stopAllSounds() {
  stopLoopAudio();
  stopOneShots();
  stopRingback();
  stopIncomingRing();
  stopBusyTone();
  stopOsc();
}
