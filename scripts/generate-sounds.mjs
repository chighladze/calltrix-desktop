// Regenerate the four call progress tones. Keep the bundled incoming.mp3 intact.
// Optional regeneration requires FFmpeg with libmp3lame. No input recordings.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';

const rate = 44100;
const folder = new URL('../public/sounds/', import.meta.url);
mkdirSync(folder, { recursive: true });

function tone(name, frequencies, duration, period = duration) {
  const samples = Buffer.alloc(Math.round(rate * period) * 2);
  for (let i = 0; i < Math.round(rate * duration); i++) {
    const t = i / rate;
    const fade = Math.min(1, t / 0.008, (duration - t) / 0.035);
    const wave = frequencies.reduce((sum, hz) => sum + Math.sin(2 * Math.PI * hz * t), 0);
    samples.writeInt16LE(Math.round(8200 * fade * wave / frequencies.length), i * 2);
  }
  const bytes = execFileSync('ffmpeg', [
    '-v', 'error', '-f', 's16le', '-ar', String(rate), '-ac', '1', '-i', 'pipe:0',
    '-map_metadata', '-1', '-fflags', '+bitexact', '-codec:a', 'libmp3lame', '-b:a', '64k',
    '-id3v2_version', '0', '-f', 'mp3', 'pipe:1',
  ], { input: samples });
  writeFileSync(new URL(name + '.mp3', folder), bytes);
}

tone('ringback', [425], 1, 5);
tone('busy', [425], 0.5, 1);
tone('connect', [950], 0.15);
tone('disconnect', [480, 620], 0.3);
