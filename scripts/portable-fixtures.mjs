// Offline test support. Only open a freshly extracted, closed smoke-test profile.
import assert from 'node:assert/strict';
import { existsSync, lstatSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DatabaseSync } from 'node:sqlite';

const [mode, token, phase] = process.argv.slice(2);
assert(['selftest', 'seed', 'verify'].includes(mode));
assert.match(token, /^[a-f0-9]{32}$/);
assert.equal(phase, mode === 'verify' ? 'relocated' : 'first');
const root = realpathSync(fileURLToPath(new URL('.', import.meta.url)));
const data = resolve(root, 'smoke-' + token, phase, 'Calltrix-Portable', 'data');
const file = join(data, 'calltrix.db');
const config = join(data, 'settings.json');
assert.equal(realpathSync(data), data);
assert.equal(existsSync(join(data, 'accounts.json')), false);
if (mode === 'selftest') {
  assert(!existsSync(file) && !existsSync(join(data, 'portable.id')));
} else {
  assert.match(readFileSync(join(data, 'portable.id'), 'utf8'), /^[a-f0-9]{8}-(?:[a-f0-9]{4}-)4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
  assert(lstatSync(file).isFile() && lstatSync(file).nlink === 1);
  assert.equal(realpathSync(file), file);
}

// Simulate an older percentage-based volume. On the next start Calltrix
// normalizes it and writes the result, proving that it used this profile.
const settings = {
  singleCallMode: true, theme: 'rose', language: 'en', startMinimized: false, alwaysOnTop: false,
  runAtStartup: false, checkUpdates: 'never', timeFormat: '12h', historyShowDate: true,
  audioRingDevice: '', audioOutputDevice: '', audioInputDevice: '', micAmplification: false,
  swLevelAdjustment: false, volumeRing: 37, volumeOutput: 1, volumeInput: 1,
  audioCodecs: 'PCMU,PCMA', vad: false, ec: true, forceCodec: false, opusStereo: false, ringtone: '',
  recordingPath: '', recordingFormat: 'wav', autoRecording: false, recordingButton: false,
  dtmfMethod: 'auto', autoAnswer: 'off', autoAnswerDelay: 0, answerHotkey: 'F8',
  doNotDisturb: false, callWaiting: true, callForwarding: 'no', forwardingNumber: '',
  forwardingDelay: 20, denyIncoming: 'button', enableNotifications: false, enableSounds: false,
  bringToFrontOnIncoming: false, randomPopupPosition: false, sourcePort: 0, rport: true,
  rtpPortMin: 0, rtpPortMax: 0, dnsSrv: false, nameserver: '', enableStun: false,
  stunServer: '', handleIpChanges: false, enableSrtp: false, handleMediaButtons: false,
  headsetSupport: false, enableLogFile: false, enableLocalAccount: false, disableMessaging: false,
  multiMonitorSupport: false, sendCrashReport: false, localDtmf: false, usersDirectory: '',
  defaultListAction: 'default', featureCodePickup: '', featureCodeBlindTransfer: '',
  featureCodeAttendedTransfer: '', enableFeatureCodePickup: false, enableFeatureCodeBlindTransfer: false,
  enableFeatureCodeAttendedTransfer: false, selectedAccountId: '', videoCaptureDevice: '',
  videoCodec: '', videoH264: false, videoH263: false, videoVp8: false, videoVp9: false, videoBitrate: 256,
};

const db = new DatabaseSync(file, { readOnly: mode === 'verify', allowExtension: false });
try {
  if (mode === 'selftest') {
    db.exec('CREATE TABLE contacts(id TEXT PRIMARY KEY, name TEXT, number TEXT);' +
      'CREATE TABLE call_history(id TEXT PRIMARY KEY, remote_name TEXT, remote_number TEXT, started_at TEXT, duration_secs INTEGER);');
  } else {
    assert.equal(db.prepare('SELECT count(*) AS n FROM schema_migrations WHERE version BETWEEN 1 AND 5').get().n, 5);
  }
  if (mode !== 'verify') {
    assert.equal(db.prepare('SELECT count(*) AS n FROM contacts').get().n, 0);
    assert.equal(db.prepare('SELECT count(*) AS n FROM call_history').get().n, 0);
    db.exec('BEGIN IMMEDIATE');
    db.prepare('INSERT INTO contacts(id,name,number) VALUES (?,?,?)').run(token, 'QA fixture', '2025550103');
    db.prepare('INSERT INTO call_history(id,remote_name,remote_number,started_at,duration_secs) VALUES (?,?,?,?,?)')
      .run(token, 'QA fixture', '2025550103', '2026-01-01T12:00:00Z', 9);
    db.exec('COMMIT');
    if (existsSync(config)) {
      assert(lstatSync(config).isFile() && lstatSync(config).nlink === 1);
      assert.equal(realpathSync(config), config);
    }
    writeFileSync(config, JSON.stringify(settings));
  } else {
    const saved = JSON.parse(readFileSync(config, 'utf8'));
    assert.equal(saved.theme, 'rose');
    assert.equal(saved.timeFormat, '12h');
    assert(Math.abs(saved.volumeRing - 0.37) < 0.0001);
  }
  assert.equal(db.prepare('SELECT count(*) AS n FROM contacts WHERE id=? AND name=? AND number=?')
    .get(token, 'QA fixture', '2025550103').n, 1);
  assert.equal(db.prepare('SELECT count(*) AS n FROM call_history WHERE id=? AND duration_secs=9 AND remote_number=?')
    .get(token, '2025550103').n, 1);
  assert.equal(db.prepare('PRAGMA quick_check').get().quick_check, 'ok');
} finally {
  db.close();
}
