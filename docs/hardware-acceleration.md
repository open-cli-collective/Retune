# Audio output and hardware acceleration

What Retune accelerates on each platform, what happens when the hardware
cannot do it, and which project owns each step. Update this file in the same
commit as any change to audio dependencies, their features, or CPU and GPU
flags.

**In short:** nothing needs to be switched on, and nothing is required. One
build per platform and architecture runs on every processor of that
architecture. Accelerated code is chosen when the program runs, and portable
Rust does the same work where it is missing.

## Who does what

Retune plays two kinds of tracks. They share the output, and nothing before it.

| Step | Spotify tracks (built-in player) | Local files |
| --- | --- | --- |
| Fetch and decrypt | **librespot** | Not needed |
| Decode | **librespot**, with Symphonia | **Retune**, `crates/retune-audio`, with Symphonia and libopus |
| Normalization, gapless trimming | **librespot** | Gapless trimming in Symphonia, no normalization |
| Hand over samples | **Retune**, `SpotifySink` in `playback/local.rs` | **Retune**, `playback/file.rs` |
| Channels and sample rate | **Retune**, `retune-audio/src/convert.rs` | the same |
| Queue, volume, pause, device changes | **Retune**, `retune-app/src/playback/output.rs` | the same |
| Device | cpal: CoreAudio, WASAPI or ALSA | the same |

librespot means the [fork](https://github.com/rianjs/librespot) that
`Cargo.toml` pins. Its own audio outputs are not compiled in. `SpotifySink`
implements its public `Sink` trait, so output changes belong in Retune.
Changes to fetching, decryption, Spotify decoding or normalization belong in
the fork. With Spotify Connect another device plays the audio, and none of
this applies.

## What is accelerated

| Work | macOS, Apple Silicon | Windows and Linux, x64 | Windows and Linux, ARM64 | Without it |
| --- | --- | --- | --- | --- |
| Sample-rate conversion (rubato, RustFFT) | NEON | AVX with FMA, or SSE4.1, detected at run time | NEON | Portable Rust |
| AAC and Vorbis decoding (Symphonia `opt-simd`, RustFFT) | NEON | AVX with FMA, or SSE4.1, detected at run time | NEON | Portable Rust |
| MP3, FLAC, ALAC, WAV and AIFF decoding | No | No | No | Always portable Rust |
| Opus decoding (libopus, bundled C) | NEON | SSE4.1 or AVX2, detected at run time | NEON | libopus's portable C |
| Spotify audio decryption (`aes`) | Software | AES-NI, detected at run time | Software | Portable Rust |
| Cover thumbnails | System decoder (ImageIO) | No, the original is sent | No, the original is sent | The original image |
| Window drawing | WKWebView, system managed | WebView2 on Windows, WebKitGTK on Linux, system managed | the same | The web view's software drawing |

Retune passes no GPU flags to the web view and has no setting for it. On Linux,
if a graphics driver leaves the window blank, WebKitGTK's own switch is
`WEBKIT_DISABLE_DMABUF_RENDERER=1 retune-desktop`.

## What is deliberately not accelerated

- **Audio decoding in hardware.** Decoding takes 0.01–0.12% of one core on an
  M-series Mac, 850 to 10,000 times faster than playback. AudioToolbox, Media
  Foundation or a DSP offload would add three platform code paths and their
  failures to save nothing that can be measured.
- **A build that requires SIMD.** Converting 44.1 to 48 kHz takes 0.065% of
  one core with NEON and 0.082% with RustFFT's SIMD removed. Every supported
  processor has SSE2 or NEON, so the portable path rarely runs. AVX is what
  differs between machines, and requiring it would gain nothing here.
- **AES instructions on ARM.** `aes` 0.8 needs `--cfg aes_armv8` for them.
  Decrypting a 320 kbps stream in software takes about 0.01% of one core.
- **`-C target-cpu`.** It would make a build crash on older processors. Do not
  add it to release builds.

## Output on each platform

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Interface | CoreAudio | WASAPI, shared mode | ALSA, usually PipeWire or PulseAudio behind it |
| Format | What the device already runs at. Retune converts | the same | the same |
| Default device changes | The system moves the stream | The stream is reported lost and reopened | Handled by PipeWire or PulseAudio |
| Device disappears or changes rate | Reopened on the current default device | the same | the same |
| Pause | Device released | Device released | Device released, or silence if it cannot pause |

Output falls back in this order:

1. The default device at its current format with a buffer of about 40 ms.
2. The same with the system's own buffer size, then the device's other formats.
3. Any other output device.
4. After losing a device, one second of retries.
5. Playback pauses at its position and says why. Play tries again.

The built-in Spotify player parks its dedicated decoder thread when the
queue fills. On all platforms the device callback checks a sample position
and wakes that thread by reference once per refill. The producer initializes
the queue mutex before stream creation and installs the waker. Signaling adds
no callback allocation, mutex or channel send. The operating system schedules
the awakened thread. A timeout on the producer keeps device recovery
independent of callback activity.

A device that reports no error but takes no samples for three seconds is
reopened once, and then treated as lost.

## Checking it

- `cargo test -p retune-audio` checks conversion accuracy, length and channels
  on whatever the processor supports. CI runs it on macOS ARM64, Windows x64
  and Ubuntu x64 for pull requests that are not drafts, and on ARM64 for
  `main`.
- `cargo test -p retune-app --lib real_device -- --ignored` plays silence or a
  short clip on the default device. It covers pausing, a reopened device, and
  librespot's player without a Spotify account.
- The log has an `Audio output:` line with the format each time a device opens,
  and a line when one is lost.

Checked by hand so far: macOS on Apple Silicon, with NEON and with RustFFT built
without any SIMD. On Windows x64 and Ubuntu x64, CI builds the app and passes
every test that needs no audio device. Playback on real Windows and Linux
devices, and switching devices there, has not been tried.

## Rules for changes

1. Detect at run time, and keep the portable path. Never assume an instruction
   set because of the platform.
2. A device, driver or format failure must fall back or pause. It must not end
   the player or the process. librespot's player panics if a sink's `start`
   fails, so `SpotifySink` reports that from its next `write`.
3. Nothing in `render` in `playback/output.rs` may wait, allocate or log. It
   runs on the device's thread.
4. Measure first, and record the numbers in the
   [scorecard](performance/scorecard.md).
