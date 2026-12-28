# Dialer

The Dialer is the compact call screen in the current Windows-first alpha.
Account registration is an explicit action: use the Online status control in
the title bar before placing a call.
Switching accounts waits for the previous account to confirm Offline. Online
and Call are unavailable during that transition. If unregistration fails, the
previous account remains selected so the user can retry.

Use a trusted test network. Review the [connection setting](../README.md#connect-a-test-account)
before going online. The active call view and compact call bar show the
protection reported for a connected or held call. **TLS + SRTP** means
encrypted signaling and audio to your provider. **Audio unencrypted**
means only signaling uses TLS. **Unencrypted** applies to UDP, TCP and
UDP + TCP with plain RTP. Hover over the title bar status or focus it
with the keyboard to read the full warning.
If you see **Security unknown**, treat the call as unprotected.

## Receive a call

Use Answer, Decline or Transfer in the separate incoming window. Calltrix
can place it over the main window when space is limited. Turn off
**Bring to Front on Incoming Call** to avoid requesting keyboard focus.
The configured answer shortcut works once its setting has loaded.
If a window cannot be shown, a recovery card keeps the actions available.

## Place a call

1. Add a SIP account in Settings if none exists, then choose it from the account
   selector. Check the status in the title bar. If **Call** is unavailable,
   hover over it to see why. The selected account must be enabled, use
   supported options and be Online.
2. Type a number or use the keypad. Use **Clear number** or Backspace to edit
   it. Press **Call** or Enter to submit. An incoming call takes priority over
   starting another outgoing call.
3. **Redial** fills the number field with a recent outgoing number when one is
   available; it does not start the call. **Contact** opens the add-contact form
   with the current number.

The account selector and Audio Levels are keyboard-accessible dialogs. Tab and
Shift+Tab stay within an open dialog, Escape closes it, and focus returns to the
opening control when that control is still present. Account and Redial loading
failures offer Retry; failed DND and volume saves are reported without silently
changing the confirmed setting.

## Audio and Do Not Disturb

The vertical sliders beside the speaker and microphone buttons adjust their
configured volume. They support pointer and keyboard range input and use the
same saved values as Audio Levels. A failed save restores the confirmed value
and shows an error below the call controls; a new adjustment clears that error
while its save is pending. These bars show volume settings,
not live audio activity; they do not start idle microphone capture.

**Audio** opens speaker and microphone volume controls, level meters, and a
manual microphone loopback test. The idle Dialer has no always-on microphone
meter; opening Audio Levels can use the microphone for its meter.

**DND** toggles Do Not Disturb. Its pressed state reflects the saved setting;
while saving, another toggle is blocked. If saving fails, the previous setting
stays in effect and an error is shown. When enabled, Do Not Disturb rejects new
incoming calls.

## During a call

The active-call screen keeps End, Hold/Resume, mute, speaker, DTMF, Audio and
blind transfer available according to the call state. Pending or unconfirmed
actions remain visible. A blind transfer reports progress while the SIP result
is pending and shows a failure if the request does not complete successfully.
The active-call area can scroll when its content is taller than the window.

Video, conference mixing and attended transfer are outside this alpha's
supported call path. See the [compatibility matrix](COMPATIBILITY_MATRIX.md)
and the [security warning](../README.md#compatibility-and-limitations) before testing with a SIP
service. Provider and device compatibility, and layout at the minimum window
size or increased display scale, still require native manual verification.
