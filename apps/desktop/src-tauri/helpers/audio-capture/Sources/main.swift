import Cocoa
import ScreenCaptureKit
import AVFoundation

// All status/errors go to stderr — stdout is the raw audio data pipe.
func log(_ msg: String) {
    FileHandle.standardError.write(Data("\(msg)\n".utf8))
}

class AudioCapture: NSObject, SCStreamOutput {
    private var stream: SCStream?
    private let sampleRate: Int = 48000
    // Set on the first audio buffer that actually carries data. Used by the
    // post-start watchdog to tell "tap started" apart from "tap delivering
    // audio" — startCapture() can succeed while the system-audio tap stays
    // silent, which silently drops the remote party from the transcript.
    private var receivedFirstBuffer = false
    // Diagnostics for root-causing a silent/dead tap from one call's log:
    // when the tap went live, and the arrival time of the previous buffer so we
    // can flag a mid-session stall (e.g. an audio-route change the tap didn't
    // follow). DispatchTime is monotonic — safe across wall-clock changes.
    private var captureStart: DispatchTime?
    private var lastBufferTime: DispatchTime?

    func start() async throws {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
        guard let display = content.displays.first else {
            log("ERROR: no displays found")
            exit(1)
        }

        let excluded = content.applications.filter {
            $0.bundleIdentifier == Bundle.main.bundleIdentifier
        }

        let filter = SCContentFilter(display: display, excludingApplications: excluded, exceptingWindows: [])

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.sampleRate = sampleRate
        config.channelCount = 1
        config.excludesCurrentProcessAudio = true
        // Minimize video overhead — we only want audio
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1) // 1 fps max

        log("SAMPLE_RATE:\(sampleRate)")

        let stream = SCStream(filter: filter, configuration: config, delegate: nil)
        self.stream = stream

        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: .global(qos: .userInteractive))
        try await stream.startCapture()
        captureStart = DispatchTime.now()
        log("STATUS:capturing")

        // ScreenCaptureKit delivers audio buffers continuously once the tap is
        // live (silence included), so the absence of ANY buffer within 5s means
        // the tap is dead despite startCapture succeeding. The parent enforces
        // the matching readiness gate (start_system_audio_into kills this helper
        // and falls back to mic-only when no frame arrives); this is the
        // helper-side diagnostic counterpart and never blocks or exits.
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 5) { [weak self] in
            if self?.receivedFirstBuffer != true {
                log("WARN: no system-audio frames within 5s of startCapture — tap appears silent/dead")
            }
        }
    }

    func stop() async {
        if let stream = stream {
            try? await stream.stopCapture()
            self.stream = nil
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio else { return }
        guard sampleBuffer.isValid else { return }

        guard let blockBuffer = sampleBuffer.dataBuffer else { return }
        let length = blockBuffer.dataLength
        guard length > 0 else { return }

        // Diagnostics (one line per session + anomaly-only) — local log, no
        // content, no audio retained, no UI. Discriminates the failure modes:
        // a missing first_audio line = tap never delivered; a gap warning =
        // tap stalled mid-call; first_audio present + continuous but the
        // forwarder reports ~0 RMS = tap captured the wrong/silent source.
        let now = DispatchTime.now()
        if !receivedFirstBuffer {
            receivedFirstBuffer = true
            if let start = captureStart {
                let ms = Double(now.uptimeNanoseconds &- start.uptimeNanoseconds) / 1_000_000
                log(String(format: "STATUS:first_audio_after_%.0fms", ms))
            }
        } else if let last = lastBufferTime {
            let gapMs = Double(now.uptimeNanoseconds &- last.uptimeNanoseconds) / 1_000_000
            if gapMs > 2000 {
                log(String(format: "WARN: system-audio gap of %.0fms — tap may have stalled mid-session", gapMs))
            }
        }
        lastBufferTime = now

        var dataPointer: UnsafeMutablePointer<Int8>?
        var lengthAtOffset: Int = 0
        let status = CMBlockBufferGetDataPointer(blockBuffer, atOffset: 0, lengthAtOffsetOut: &lengthAtOffset, totalLengthOut: nil, dataPointerOut: &dataPointer)

        guard status == kCMBlockBufferNoErr, let ptr = dataPointer else { return }

        // ScreenCaptureKit delivers f32 PCM — write raw bytes to stdout
        let data = Data(bytes: ptr, count: lengthAtOffset)
        FileHandle.standardOutput.write(data)
    }
}

/// Voice-processed microphone capture via AVAudioEngine.
///
/// `setVoiceProcessingEnabled(true)` turns on Apple's Voice-Processing I/O:
/// acoustic echo cancellation (references the system audio OUTPUT, so it
/// cancels speaker playback — the remote party / any media — out of the mic),
/// plus noise suppression and automatic gain control. This is the same
/// OS-level AEC we already get on Windows via the `eCommunications` endpoint,
/// and the same technique Zoom / Meet / Granola use to keep the mic clean on
/// laptop speakers. Output is raw f32 mono to stdout, identical framing to the
/// system-audio path so the Rust parent reads it the same way.
class MicCapture {
    private let engine = AVAudioEngine()
    private var converter: AVAudioConverter?
    private var configObserver: NSObjectProtocol?

    // We resample to a FIXED 16 kHz mono inside the helper rather than emitting
    // the device's native rate. The Rust parent latches the SAMPLE_RATE once;
    // if we streamed the native rate, a mid-session audio-route change (plugging
    // /unplugging headphones, default-device switch) that lands on a device with
    // a different mic rate (AirPods ~24k vs built-in 48k) would be resampled
    // with the wrong ratio downstream — which reads as "the founder's voice
    // stopped". A fixed output rate makes the byte stream invariant to the route.
    private let targetRate: Double = 16000
    private lazy var targetFormat: AVAudioFormat = AVAudioFormat(
        commonFormat: .pcmFormatFloat32,
        sampleRate: targetRate,
        channels: 1,
        interleaved: false
    )!

    func start() throws {
        // Handshake: the parent reads this off stderr. Fixed, emitted once.
        log("SAMPLE_RATE:\(Int(targetRate))")
        try configure()

        // AVAudioEngine tears itself down on a hardware-config change (audio
        // route / sample-rate change). Without handling this, unplugging or
        // plugging headphones mid-call silently kills the mic tap and the
        // founder disappears from the transcript. Rebuild the tap + converter
        // for the new device and restart the engine so the mic keeps flowing.
        configObserver = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: engine,
            queue: .main
        ) { [weak self] _ in
            self?.reconfigure()
        }
    }

    private func configure() throws {
        let input = engine.inputNode
        // Must be enabled before the engine starts. Throws on unsupported
        // hardware/OS — the Rust parent then falls back to the raw cpal mic.
        // The property persists on the node across reconfigures, so we don't
        // re-toggle it there (re-toggling can itself trigger a config change).
        try input.setVoiceProcessingEnabled(true)

        // Voice processing ducks OTHER system audio by default — the "your
        // music goes quiet on a call" behavior. But here the remote party's
        // audio IS that other audio (it plays out the speakers), so default
        // ducking makes the live call quieter for the user. Minimize it: the
        // AEC has shown headroom on laptop speakers (clean founder channel), so
        // we don't need the extra echo margin that aggressive ducking buys.
        // macOS 14+ only; older OSes keep default ducking.
        if #available(macOS 14.0, *) {
            input.voiceProcessingOtherAudioDuckingConfiguration =
                AVAudioVoiceProcessingOtherAudioDuckingConfiguration(
                    enableAdvancedDucking: false,
                    duckingLevel: .min
                )
        }

        installTapAndStart(on: input)
    }

    private func installTapAndStart(on input: AVAudioInputNode) {
        let inFormat = input.outputFormat(forBus: 0)
        // AVAudioConverter handles anti-aliased sample-rate conversion and any
        // channel mixdown to our fixed 16 kHz mono target.
        converter = AVAudioConverter(from: inFormat, to: targetFormat)

        input.installTap(onBus: 0, bufferSize: 4096, format: inFormat) { [weak self] buffer, _ in
            self?.emit(buffer)
        }

        engine.prepare()
        do {
            try engine.start()
            log("STATUS:capturing")
        } catch {
            log("ERROR: mic engine start failed: \(error.localizedDescription)")
        }
    }

    private func emit(_ buffer: AVAudioPCMBuffer) {
        guard let converter = converter else { return }
        let srcRate = buffer.format.sampleRate
        guard srcRate > 0 else { return }
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * targetRate / srcRate) + 16
        guard let out = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: capacity) else { return }

        var consumed = false
        var convErr: NSError?
        let status = converter.convert(to: out, error: &convErr) { _, inStatus in
            if consumed {
                inStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            inStatus.pointee = .haveData
            return buffer
        }
        guard status != .error else { return }

        let frames = Int(out.frameLength)
        guard frames > 0, let ch = out.floatChannelData else { return }
        let data = Data(bytes: ch[0], count: frames * MemoryLayout<Float>.size)
        FileHandle.standardOutput.write(data)
    }

    private func reconfigure() {
        let input = engine.inputNode
        input.removeTap(onBus: 0)
        if engine.isRunning { engine.stop() }
        installTapAndStart(on: input)
        log("STATUS:reconfigured_after_route_change")
    }

    func stop() {
        if let obs = configObserver {
            NotificationCenter.default.removeObserver(obs)
            configObserver = nil
        }
        engine.inputNode.removeTap(onBus: 0)
        engine.stop()
    }
}

// --- Entry point ---

// Intentionally NOT setting NSApp.setActivationPolicy here.
//
// We tried .prohibited (beta.5/6) and .accessory (beta.7) to hide
// the helper's auto-bootstrapped NSApplication from the Dock. Both
// silently broke ScreenCaptureKit's system audio attribution: the
// helper kept reporting "capturing" but either delivered no system
// audio (.prohibited) or returned audio that the parent attributed
// incorrectly (.accessory). End result: the prospect's voice ended
// up either silent or attributed to the founder's mic channel.
//
// Default `.regular` is the only policy that works reliably for
// ScreenCaptureKit's audio tap on macOS 13+. Cost: a second Nugget
// icon appears in the Dock for the duration of each session. That's
// an annoying-but-correct UX bug we'll fix later via a different
// route (separate bundle ID + LSUIElement plist, or a parent-side
// setActivationPolicy override). DON'T re-add an activation-policy
// call here without first verifying speaker attribution is correct
// on a real call (founder = ch0, prospect = ch1 in the live
// transcript).

// Permission probe mode: report mic authorization without prompting or
// starting capture, then exit. Used by the app's permission-health check.
// Prints the AVAuthorizationStatus rawValue (0 notDetermined, 1 restricted,
// 2 denied, 3 authorized) to stdout.
if CommandLine.arguments.contains("--check-mic-permission") {
    let status = AVCaptureDevice.authorizationStatus(for: .audio)
    print(status.rawValue)
    exit(0)
}

// Mic mode: capture the voice-processed (echo-cancelled) microphone instead
// of the system audio. Same stdout/stderr protocol as the default mode.
let micMode = CommandLine.arguments.contains("--mic")

// Handle SIGTERM / SIGPIPE gracefully
signal(SIGTERM) { _ in
    log("STATUS:stopped (SIGTERM)")
    exit(0)
}
signal(SIGPIPE) { _ in
    exit(0)
}

let capture = AudioCapture()
let micCapture = MicCapture()

if micMode {
    do {
        try micCapture.start()
    } catch {
        log("ERROR: \(error.localizedDescription)")
        exit(1)
    }
} else {
    // Start system-audio capture
    Task {
        do {
            try await capture.start()
        } catch {
            log("ERROR: \(error.localizedDescription)")
            exit(1)
        }
    }
}

// Wait for stdin EOF or a line as stop signal, then exit
DispatchQueue.global(qos: .utility).async {
    _ = readLine()
    log("STATUS:stopped (stdin)")
    exit(0)
}

// Keep the run loop alive for ScreenCaptureKit callbacks
RunLoop.current.run()
