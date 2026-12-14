# Call Quality Diagnostics (D2-003)

The backend exposes a safe diagnostics snapshot for active calls via a Tauri command:

- command: `get_call_quality_diagnostics`
- frontend wrapper: `callApi.getQualityDiagnostics()`

## Snapshot Contents
- Call state (`state`), codec (`codec`), duration (`durationSecs`)
- Remote RTP availability (`hasRemoteAddr`), local RTP port (`localPort`), and
  direction-aware expectations (`rtpTxExpected`, `rtpRxExpected`). Expectations
  combine the negotiated RFC3264 direction with local hold policy.
- Jitter-buffer queue state: `jbCurrentDepth`, `jbTargetDepth`, accepted/played
  packets, and duplicate/late counters
- RFC3550 interarrival jitter: `jbInterarrivalJitterTicks` and
  `jbInterarrivalJitterPeakTicks` use the 8 kHz G.711 RTP clock. The in-call
  panel converts both values to milliseconds (`ticks / 8`) for display. The
  current estimator resets with a confirmed stream/media reset; the peak is a
  call-lifetime maximum and remains available across those resets.
- Independent downlink causes: confirmed network gaps
  (`jbNetworkGapFrames`), concealment (`jbPlcGenerated`), active empty playout,
  rebuffer events/frames, capacity discards, intentional latency trims, stream
  resets, and SSRC switches. Startup prefetch is counted separately and is not
  reported as packet loss.
- Realtime RTP callback metrics: `rtpInputOverruns`, `rtpInputLatencyDrops`,
  `rtpSendLateFrames`, `rtpOutputUnderruns`
  (`rtpInputOverruns` combines raw device-rate and processed 8 kHz queue
  drops, so treat any increase as a fault rather than comparing its absolute
  value between devices with different sample rates.)
- Local-uplink levels: `rtpUplinkRmsDbfs`, `rtpUplinkPeakDbfs`,
  `rtpInputLimiterHits`, and `rtpInputProcessedSamples`
- Microphone pacing metrics: `rtpInputStarvationFrames`,
  `rtpInputStarvationSamples`, `rtpInputDriftExpandedFrames`,
  `rtpInputDriftCompressedFrames`, and `rtpInputQueueDepthSamples`
- RTP sender metrics: `rtpTxPackets`, `rtpTxWouldBlock`, and `rtpTxErrors`
  (`rtpTxWouldBlock` also includes transient timeout/interrupted sends)
- Remote media source refresh count (`rtpRemoteSourceChanges`) for NAT or PBX
  media-path changes. A changed address must first pass bounded consecutive RTP
  sequence/timestamp probation, and a changed SSRC must also be accepted by the
  jitter stream probation before it can become the outbound RTP destination.
- Received RTP packets: `recvPackets`
- Receive-contract rejects: `rtpRxWrongPayloads` for the other static G.711
  payload type and `rtpRxInvalidPayloadSizes` for frames that are not exactly
  160 bytes / 20 ms. Auxiliary RTP payloads such as telephone events and
  comfort noise are ignored rather than misdecoded as speech.

## In-Call View
- Active calls show a compact quality indicator while RTP diagnostics are
  available.
- After the first sample, the indicator evaluates counter deltas from the most
  recent polling interval. Old cumulative loss therefore remains available in
  the panel without leaving a healthy recovered call in a permanent warning
  state. The panel explicitly labels its counters as call totals.
- `Mic gain` warns when the one-second measured speech level is close to
  clipping or recent limiter activity exceeds 2%; `RTP RX` identifies media
  that violates the negotiated codec/frame contract.
- `No TX`, `No RX`, uplink, and downlink checks run only when that RTP direction
  is expected. When local hold or `a=inactive` disables both directions, the
  indicator shows the neutral `Paused` state instead of a media failure.
- Late RTP send ticks are classified as `Uplink`; network gaps, late receive
  packets, PLC/rebuffering, and output underruns are classified as `Jitter`.
- The quality panel exposes codec, RTP TX/RX packet counts, the exact pre-G.711
  uplink RMS/peak, limiter activity, mic queue/starvation/drift, UDP send
  failures, current/target jitter depth, confirmed network gaps, late and
  duplicate packets, current/peak RFC3550 network jitter, PLC, empty/rebuffer
  playout, capacity/latency decisions, input/output underruns, bounded-latency
  mic drops, late send ticks, and media-source updates.
- Use these counters during live comparisons with known-good softphones to
  distinguish missing RTP, network jitter/loss, output starvation, and
  microphone capture drops.

## Checking the first three seconds with Asterisk

Open **Call History → Call details → View call report → RTP after answer**.
Compare the same call leg and time interval on both sides. Calltrix starts
the interval when it sends the full incoming answer or accepts the outgoing
final answer with compatible audio. Earlier media is counted separately.

| Observation | What to check |
| --- | --- |
| No first packet in an expected direction | Check connected duration and the end reason. On a short call the final sample can precede the three-second stall warning. |
| Received stays at zero | Compare with Asterisk TX towards Calltrix. If the PBX sent packets, check the media route, codec, frame size and receive-contract warnings. |
| Sent stays at zero | Check the negotiated direction, hold and local send errors. Compare with Asterisk RX from Calltrix. Microphone mute can still send silence. |
| First packet arrives after three seconds | Compare its delay with the after-answer totals and any hold or resume. The initial count can be zero even when audio later flows. |
| Both directions have packets but audio is missing | Check microphone and speaker mute, device availability, capture levels and playout warnings. Packet counts alone cannot confirm speech. |

Use the [report field definitions](DESKTOP_RELIABILITY.md#local-troubleshooting)
to distinguish an absent measurement from a measured zero. For a test call,
record the answer method, expected directions, first-packet delays, counts,
ACK status and end reason. Keep subscriber identifiers and raw traffic out
of shared test notes.

## Audio Level Controls
- Speaker and microphone volume changes are applied to active RTP sessions.
- The standalone microphone level/test stream is used only while no call owns
  application audio. Outgoing setup and accepted incoming ringing release it
  in the backend before RTP can start, including zero-delay auto-answer. An
  exact zero from a silent active RTP stream remains authoritative instead of
  falling back to a second microphone stream.
- Microphone Boost can be enabled from Audio settings or the in-call Audio Levels panel.
- Runtime gain is bounded to avoid unbounded amplification when imported settings contain percentages.
- Fresh profiles start at 70% microphone volume with Boost disabled. Once the
  user changes and saves the level, that exact value is loaded on future
  launches; the recommended default never migrates an existing saved value.
- Legacy/imported percentage-form volume values are normalized once at the
  settings boundary, so `70` and `0.70` both appear and run as 70%.
- The Audio settings, dialer, and active-call volume panels provide a
  microphone-only Reset action. It restores the same recommended state (70%,
  Boost off) and leaves devices, speaker/ring levels, SIP, and all other app
  settings unchanged.
- Settings surfaces persist only the fields they changed. A frontend queue
  preserves invocation order, while the backend atomically merges, normalizes,
  writes, and publishes each patch under one settings lock. This keeps rapid
  volume saves, account selection, and settings forms from reverting
  one another; a failed volume save restores the last persisted UI values.
- Microphone volume sliders use the same boost-aware starting-point guide in
  Audio settings, the dialer, and the active-call panel: 50-79% is green,
  80-94% is amber, and 95-100% is red without Boost. Visible labels and
  accessible value text accompany the color. With Boost enabled the guide
  accounts for its x3 software-gain multiplier, so a boosted 70% is not shown
  as a recommended setting.
- Slider color describes configured software gain, not measured clipping. The
  post-gain uplink dBFS and limiter diagnostics remain authoritative while the
  user speaks.
- RTP capture and playback keep the G.711 8 kHz path band-limited during
  device sample-rate conversion to reduce aliasing artifacts.
- Microphone capture removes very low-frequency rumble/DC bias and
  soft-limits boosted peaks before G.711 encoding to reduce clipping.
- Capture resampling is streaming and callback-boundary invariant. The sender
  uses a short two-frame prebuffer, then smoothly expands 159 or compresses 161
  source samples to the required 160-sample G.711 frame when device clocks
  drift. Correction requires persistent queue pressure so normal batched audio
  callbacks are not mistaken for clock drift. A real shortfall keeps available
  speech and fades only the missing tail; a fully drained source briefly
  re-primes and crossfades when capture recovers.
- PCMA encoding uses the standard G.711 A-law segment mantissa and is covered
  by golden boundary vectors plus an exhaustive 16-bit input-domain test.
- Jitter pop, playback resampling and telephone-band filtering run on a
  dedicated playout worker. The Windows alpha disables local recording,
  including the remote party's audio. A bounded lock-free ring feeds
  F32/I16/U16 device callbacks, which only consume ready samples, apply current
  volume/mute state, convert format, and smooth underruns. A 40 ms device-rate
  cushion plus bounded ±1-sample clock correction keeps callback scheduling and
  device-clock drift out of the jitter mutex.
- Confirmed missing/empty playout uses attenuated last-frame PLC. Five
  millisecond allocation-free crossfades join real audio to PLC and PLC back to
  recovered RTP, limiting boundary clicks while preserving the recovered frame
  bit-exactly after the transition.
- SSRC changes require two consecutive packets within a bounded window with
  matching 20 ms sequence/timestamp progression. A single rogue packet cannot
  replace the active stream, and a confirmed A-to-B-to-A return remains valid.
  Hold/direction resets preserve the prior sequence watermark so delayed audio
  from before a reset cannot be replayed after resume.
- Short playback starvation is smoothed toward silence instead of hard-cutting
  output samples; `rtpOutputUnderruns` records affected playback callbacks
  once each rather than mixing callback and sample counts. Output-device
  recovery replaces the complete stream/worker/ring pipeline and retries after
  transient rebuild failures. While no device pipeline is available, a gated
  20 ms fallback keeps post-jitter playout on the media clock. It hands
  ownership to the rebuilt worker only after
  stopping and joining, so two consumers never pop the jitter buffer.
- The local microphone Test path uses a short prebuffer and sample-rate conversion, so a slight delay is expected during clean loopback playback.

## Interpreting Uplink Levels

- `rtpUplinkRmsDbfs` and `rtpUplinkPeakDbfs` cover the most recent one second
  of the exact PCM passed to G.711. Values are finite and clamped to
  `-96..=0 dBFS`; they become `-96 dBFS` during mute/hold silence.
- As a starting production gate, normal active speech should usually sit near
  -24 to -16 dBFS RMS with peaks near -9 to -3 dBFS.
- The limiter percentage displayed in the panel is cumulative for the current
  call. After the second diagnostics snapshot, the overall status evaluates
  limiter activity from the latest polling interval; activity above 2% changes
  the status to `Mic gain`. Before a recent interval exists, the cumulative
  ratio provides the same fallback warning.
- Drift expansion/compression is informational and may rise slowly. Starvation,
  emergency latency drops, TX would-block, and TX errors should remain zero in
  a clean call after warm-up.

The local stereo WAV records local PCM before G.711 encoding. Its remote
channel is now written after packet reorder/jitter/PLC, in the same playout
order heard by the user, including output-device recovery intervals. Use a
PBX- or remote-side WAV for an authoritative comparison between Calltrix and a
known-good SIP client.
Match the input device, level, codec, `ptime`, account, and route in both clients.

## Current Scope

The production audio path currently supports narrowband PCMA/PCMU at 8 kHz and
20 ms packetization. The stored `ec`, `vad`, and `opusStereo` settings are not a
substitute for an implemented AEC/noise-suppression/AGC or Opus media pipeline.
Those capabilities require separate DSP/codec integration and end-to-end PBX
validation.

SDP audio negotiation therefore accepts an omitted `ptime` (normalized to
20 ms) or an explicit `a=ptime:20`. Other packet durations fail closed because
the current jitter path stores fixed 160-sample G.711 frames and would otherwise
pad or truncate speech. A valid `maxptime` may be greater than 20 ms, but it must
not prohibit the negotiated 20 ms frame. Rejected audio media, offers without a
common static PCMA/PCMU payload, and malformed media attributes are answered
with `488 Not Acceptable Here` instead of silently falling back to PCMU.

## Security Constraints
- Diagnostics do not include SIP credentials.
- Diagnostics do not return full subscriber numbers or SIP URI values.
- Logging must follow the policy in `SECURITY_LOGGING_POLICY.md`.
- RTP source/SSRC probation reduces accidental or unauthenticated source
  switching, but it is not cryptographic media authentication. End-to-end RTP
  confidentiality and authenticity require a separately validated SRTP path.
