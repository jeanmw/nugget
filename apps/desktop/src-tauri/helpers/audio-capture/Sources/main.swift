import Cocoa
import CoreAudio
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
    private var configObserver: NSObjectProtocol?
    private var reportedRate = false

    func start() throws {
        try configure()

        // AVAudioEngine tears itself down on a hardware-config change (audio
        // route / sample-rate change). Without handling this, unplugging or
        // plugging headphones mid-call silently kills the mic tap and the
        // founder disappears from the transcript. Rebuild the tap and restart
        // the engine on the new device so the mic keeps flowing. Voice
        // processing keeps the input format (and thus the rate reported below)
        // stable across the switch, so the parent's latched rate stays valid.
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

        // Disable VPIO's automatic gain control, keeping AEC + noise
        // suppression. The macOS input-gain slider is GLOBAL shared state:
        // our AGC and a conferencing app's own auto-level (Zoom's
        // "automatically adjust microphone volume") fight over it, and the
        // loser's outbound mic goes quiet for the far end — dogfood
        // 2026-07-16: the remote party could barely hear the founder on
        // laptop speakers whenever a session was live. We never needed AGC
        // (Deepgram is robust to level); the attribution win comes from the
        // AEC, which this does not touch. macOS 14+; older OSes keep AGC —
        // acceptable, the dogfood fleet is Sonoma+.
        if #available(macOS 14.0, *) {
            input.isVoiceProcessingAGCEnabled = false
        }

        installTapAndStart(on: input)
    }

    private func installTapAndStart(on input: AVAudioInputNode) {
        let format = input.outputFormat(forBus: 0)
        // Handshake: the parent reads this off stderr once to know the PCM rate
        // (it resamples to 16 kHz). Voice processing keeps the format stable
        // across reconfigures, so we report only on the first install.
        if !reportedRate {
            log("SAMPLE_RATE:\(Int(format.sampleRate))")
            reportedRate = true
        }

        input.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in
            guard let channelData = buffer.floatChannelData else { return }
            let frames = Int(buffer.frameLength)
            guard frames > 0 else { return }
            // Channel 0 (voice processing yields a mono near-end signal).
            let data = Data(bytes: channelData[0], count: frames * MemoryLayout<Float>.size)
            FileHandle.standardOutput.write(data)
        }

        engine.prepare()
        do {
            try engine.start()
            log("STATUS:capturing")
        } catch {
            log("ERROR: mic engine start failed: \(error.localizedDescription)")
        }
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

/// Single-stream mic + system capture on a shared ScreenCaptureKit clock.
///
/// Spike goal: prove that pulling BOTH the microphone (`.microphone`, macOS 15+)
/// and system audio (`.audio`) out of ONE SCStream yields a time-aligned pair.
/// Because both buffer types are stamped by the same stream clock, aligning each
/// source on its presentation timestamp — rather than on arrival order or two
/// independent device clocks — keeps mic and system sample-accurate to each
/// other, which is the precondition for offline acoustic echo cancellation. Both
/// sources are resampled to a canonical 16 kHz mono Float32 grid and written as
/// an L=mic / R=system stereo WAV so the pair can be inspected/aligned later.
@available(macOS 15.0, *)
final class SyncedCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    private let outputPath: String?
    private let streamToStdout: Bool
    private let targetRate: Double = 16000
    private var stream: SCStream?
    private var pumpTimer: DispatchSourceTimer?
    // Stored (not inline-created) so the timer tick and the final flush in
    // finishStreaming() serialize on the SAME serial queue — that's what makes
    // their flushReady() calls, and thus their stdout writes, FIFO-ordered.
    private let pumpQueue = DispatchQueue(label: "com.nugget.synced-capture-stream-pump")

    // Guards the shared timelines below: capture callbacks run on the SCStream
    // handler queue while the stop/flush path snapshots from another thread.
    private let lock = NSLock()
    private var t0: CMTime?
    private var micSamples: [Float] = []
    private var sysSamples: [Float] = []
    // Frames already dropped from the FRONT of micSamples/sysSamples in
    // streaming mode (WAV mode never calls flushReady(), so this stays 0
    // there and finishAndWrite's full-array behavior is unchanged). place()
    // subtracts this from an absolute PTS-derived index to get the index
    // into the current (compacted) array, so growing the arrays in place()
    // and shrinking them in flushReady() stay consistent with each other.
    private var baseOffset: Int = 0
    private var didFinish = false

    // Route-change / stream-death recovery (streaming mode only).
    //
    // An SCStream binds its `.microphone` source to the default input device
    // present AT START and never re-binds. If that device later disappears
    // (headphones unplugged / AirPods off), the whole stream — both outputs —
    // dies, silently when no delegate is set. Dogfood 2026-07-21: a session
    // started on AirPods lost ALL transcription ~26s after taking them off,
    // with zero errors logged; a session started on the built-in mic survived
    // four route flips because its bound device never vanished (and kept
    // capturing from the built-in mic even with AirPods in). So: rebuild the
    // stream against the CURRENT default input on (a) a default-input route
    // change, (b) `didStopWithError`, (c) a >10s buffer gap the other two
    // didn't catch. `epochFrames` splices the new stream's PTS timeline (its
    // clock restarts at zero) onto the end of the old one so mic/sys stay
    // aligned to each other and stdout framing is continuous.
    private var epochFrames: Int = 0
    private var lastAnyBufferAt: DispatchTime?
    private var lastMicBufferAt: DispatchTime?
    private var rebuildScheduled = false
    private var rebuildInProgress = false

    // Mic and system may arrive at different rates/channel layouts, so each
    // source keeps its own converter; reusing it preserves resampler continuity
    // across buffers of the same stream. Only ever touched on the handler queue.
    private var micConverter: AVAudioConverter?
    private var micInputFormat: AVAudioFormat?
    private var sysConverter: AVAudioConverter?
    private var sysInputFormat: AVAudioFormat?
    private let outputFormat: AVAudioFormat

    init(outputPath: String? = nil, streamToStdout: Bool = false) {
        self.outputPath = outputPath
        self.streamToStdout = streamToStdout
        self.outputFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32,
            sampleRate: targetRate,
            channels: 1,
            interleaved: false
        )!
        super.init()
    }

    func start() async throws {
        // Handshake the Rust parent reads off stderr before trusting stdout,
        // same contract as AudioCapture/MicCapture's mono modes.
        if streamToStdout {
            log("SAMPLE_RATE:\(Int(targetRate))")
        }

        try await createAndStartStream()

        if streamToStdout {
            // pumpTimer is assigned once here and read once in finishStreaming;
            // not lock-guarded because NSLock is unavailable in this async
            // context (Swift 6 errors on it), and the flush ORDER — the race
            // that mattered — is already handled by serializing every flush on
            // pumpQueue.
            let timer = DispatchSource.makeTimerSource(queue: pumpQueue)
            timer.schedule(deadline: .now() + .milliseconds(100), repeating: .milliseconds(100))
            timer.setEventHandler { [weak self] in
                self?.flushReady()
                self?.checkStall()
            }
            timer.resume()
            pumpTimer = timer

            installDefaultInputListener()
        }
    }

    /// Build (or rebuild) the SCStream against the CURRENT default devices.
    /// Shared by first start and route-change recovery; the delegate is `self`
    /// so a mid-session stream death reaches `didStopWithError` instead of
    /// dying silently.
    private func createAndStartStream() async throws {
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
        config.sampleRate = Int(targetRate)
        config.channelCount = 1
        config.captureMicrophone = true
        config.excludesCurrentProcessAudio = true
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        self.stream = stream

        // One serial queue for both outputs so system + mic buffers (and the
        // converters/timeline state they touch) never race each other.
        let queue = DispatchQueue(label: "com.nugget.synced-capture", qos: .userInteractive)
        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: queue)
        try stream.addStreamOutput(self, type: .microphone, sampleHandlerQueue: queue)
        try await stream.startCapture()

        // Arm the stall watchdog from "capture started", so a stream that
        // never delivers (not just one that stops) also trips it.
        armStallWatchdog()

        log("STATUS:capturing")
    }

    // Synchronous lock-touching helpers for the async start/rebuild paths —
    // NSLock methods are unavailable (Swift 6: error) directly inside async
    // functions, same constraint that shaped start()'s pumpTimer handling.
    private func armStallWatchdog() {
        lock.lock()
        lastAnyBufferAt = DispatchTime.now()
        lastMicBufferAt = DispatchTime.now()
        lock.unlock()
    }

    // MARK: - Route-change / stream-death recovery

    private func installDefaultInputListener() {
        var addr = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        let status = AudioObjectAddPropertyListenerBlock(
            AudioObjectID(kAudioObjectSystemObject),
            &addr,
            pumpQueue
        ) { [weak self] _, _ in
            self?.scheduleRebuild(reason: "default-input route change")
        }
        if status != noErr {
            log("WARN: default-input listener install failed (status \(status)); relying on stall watchdog for route changes")
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        lock.lock()
        let finished = didFinish
        lock.unlock()
        if finished || !streamToStdout { return }
        log("WARN: SCStream stopped mid-session: \(error.localizedDescription); rebuilding")
        scheduleRebuild(reason: "stream stopped")
    }

    /// Debounced (500 ms): plugging/unplugging fires several route events
    /// back-to-back, and rebuilding once against the settled device is both
    /// faster and avoids churning SCK.
    private func scheduleRebuild(reason: String) {
        lock.lock()
        if didFinish || rebuildScheduled || !streamToStdout {
            lock.unlock()
            return
        }
        rebuildScheduled = true
        lock.unlock()
        pumpQueue.asyncAfter(deadline: .now() + .milliseconds(500)) { [weak self] in
            self?.beginRebuild(reason: reason)
        }
    }

    private func beginRebuild(reason: String) {
        lock.lock()
        rebuildScheduled = false
        if didFinish || rebuildInProgress {
            lock.unlock()
            return
        }
        rebuildInProgress = true
        lock.unlock()
        Task { await self.performRebuild(reason: reason) }
    }

    private func performRebuild(reason: String) async {
        let old = stream
        stream = nil
        if let old { try? await old.stopCapture() }

        rebaseTimelineForRebuild()

        do {
            try await createAndStartStream()
            log("STATUS:rebuilt_after_\(reason.replacingOccurrences(of: " ", with: "_"))")
            finishRebuild()
        } catch {
            // Exit loudly: the Rust parent's supervisor respawns a fresh
            // helper, which binds to whatever default input exists now.
            log("ERROR: stream rebuild after \(reason) failed: \(error.localizedDescription)")
            exit(1)
        }
    }

    /// Rebase the shared timeline: the new stream's PTS clock restarts at
    /// zero, so `epochFrames` pins its samples to continue immediately after
    /// everything captured so far (t0 re-latches on the first new buffer).
    /// Converters reset because the new default device may have a different
    /// native format. The old stream is stopped before this runs, so nothing
    /// races these on the handler queue.
    private func rebaseTimelineForRebuild() {
        lock.lock()
        epochFrames = baseOffset + max(micSamples.count, sysSamples.count)
        t0 = nil
        micConverter = nil
        micInputFormat = nil
        sysConverter = nil
        sysInputFormat = nil
        lock.unlock()
    }

    private func finishRebuild() {
        lock.lock()
        rebuildInProgress = false
        lock.unlock()
    }

    /// Backstop for deaths the route listener and delegate both miss: no
    /// buffers at all, or no MIC buffers (the vanished-device signature),
    /// for >10s. Runs on the 100 ms pump tick.
    private func checkStall() {
        let threshold: UInt64 = 10_000_000_000
        var stalledSide: String?
        lock.lock()
        if !didFinish && !rebuildInProgress && !rebuildScheduled {
            let now = DispatchTime.now().uptimeNanoseconds
            if let last = lastAnyBufferAt, now - last.uptimeNanoseconds > threshold {
                stalledSide = "capture"
            } else if let last = lastMicBufferAt, now - last.uptimeNanoseconds > threshold {
                stalledSide = "mic"
            }
            if stalledSide != nil {
                // Re-arm so a failed/slow rebuild retriggers at most every 10s.
                lastAnyBufferAt = DispatchTime.now()
                lastMicBufferAt = DispatchTime.now()
            }
        }
        lock.unlock()
        if let side = stalledSide {
            log("WARN: no \(side) buffers for >10s; rebuilding stream")
            scheduleRebuild(reason: "stall watchdog")
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio || type == .microphone else { return }
        guard sampleBuffer.isValid else { return }
        guard let samples = convert(sampleBuffer, isMic: type == .microphone), !samples.isEmpty else { return }

        let pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)

        lock.lock()
        if t0 == nil {
            t0 = pts
            log("STATUS:first_audio")
        }
        lastAnyBufferAt = DispatchTime.now()
        if type == .microphone { lastMicBufferAt = DispatchTime.now() }
        let offset = CMTimeGetSeconds(CMTimeSubtract(pts, t0!))
        // Clamp: a source whose first buffer is stamped slightly before the
        // other's (which set t0) would otherwise index negative. epochFrames
        // splices post-rebuild streams (whose PTS clock restarts) onto the
        // end of the pre-rebuild timeline.
        let index = epochFrames + max(0, Int((offset * targetRate).rounded()))
        if type == .microphone {
            place(samples, at: index, into: &micSamples)
        } else {
            place(samples, at: index, into: &sysSamples)
        }
        lock.unlock()
    }

    // `absoluteIndex` is the PTS-derived frame position since t0 — stable for
    // the life of the session. The array itself is compacted over time (see
    // flushReady()), so we translate to a current-array index by subtracting
    // baseOffset (the frame count already dropped from the front). A `rel`
    // that comes out negative means this buffer belongs to a region already
    // flushed and removed — shouldn't happen given PTS-ordered delivery, but
    // skip rather than corrupt/crash if it ever does.
    private func place(_ samples: [Float], at absoluteIndex: Int, into target: inout [Float]) {
        let rel = absoluteIndex - baseOffset
        guard rel >= 0 else { return }
        let end = rel + samples.count
        if target.count < end {
            target.append(contentsOf: repeatElement(0, count: end - target.count))
        }
        for i in 0..<samples.count {
            target[rel + i] = samples[i]
        }
    }

    private func convert(_ sampleBuffer: CMSampleBuffer, isMic: Bool) -> [Float]? {
        guard let fmtDesc = sampleBuffer.formatDescription,
              let asbdPtr = CMAudioFormatDescriptionGetStreamBasicDescription(fmtDesc) else { return nil }
        var asbd = asbdPtr.pointee
        guard let inputFormat = AVAudioFormat(streamDescription: &asbd) else { return nil }

        let converted: [Float]?? = try? sampleBuffer.withAudioBufferList { audioBufferList, _ -> [Float]? in
            guard let inputBuffer = AVAudioPCMBuffer(
                pcmFormat: inputFormat,
                bufferListNoCopy: audioBufferList.unsafePointer
            ) else { return nil }
            return self.resample(inputBuffer, from: inputFormat, isMic: isMic)
        }
        return converted ?? nil
    }

    private func resample(_ inputBuffer: AVAudioPCMBuffer, from inputFormat: AVAudioFormat, isMic: Bool) -> [Float]? {
        let converter = cachedConverter(for: inputFormat, isMic: isMic)
        let ratio = outputFormat.sampleRate / inputFormat.sampleRate
        let capacity = AVAudioFrameCount((Double(inputBuffer.frameLength) * ratio).rounded(.up)) + 32
        guard capacity > 0, let outputBuffer = AVAudioPCMBuffer(pcmFormat: outputFormat, frameCapacity: capacity) else { return nil }

        var consumed = false
        var conversionError: NSError?
        let status = converter.convert(to: outputBuffer, error: &conversionError) { _, inputStatus in
            if consumed {
                inputStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            inputStatus.pointee = .haveData
            return inputBuffer
        }
        guard status != .error, let channel = outputBuffer.floatChannelData else { return nil }
        return Array(UnsafeBufferPointer(start: channel[0], count: Int(outputBuffer.frameLength)))
    }

    private func cachedConverter(for inputFormat: AVAudioFormat, isMic: Bool) -> AVAudioConverter {
        if isMic {
            if micConverter == nil || !(micInputFormat?.isEqual(inputFormat) ?? false) {
                micConverter = AVAudioConverter(from: inputFormat, to: outputFormat)
                micInputFormat = inputFormat
            }
            return micConverter!
        } else {
            if sysConverter == nil || !(sysInputFormat?.isEqual(inputFormat) ?? false) {
                sysConverter = AVAudioConverter(from: inputFormat, to: outputFormat)
                sysInputFormat = inputFormat
            }
            return sysConverter!
        }
    }

    // Emits the sample-aligned prefix both timelines now cover (min of the two
    // filled lengths) so stdout never carries a mic frame without its system
    // counterpart or vice versa, then COMPACTS both arrays by dropping that
    // emitted prefix from the front and advancing baseOffset by the same
    // amount — this is what keeps streaming-mode memory bounded to the
    // un-flushed window instead of growing for the life of the call (WAV
    // mode never calls this, so finishAndWrite's full-array behavior is
    // unchanged). place() subtracts baseOffset from the absolute PTS-derived
    // index before indexing, so a frame that lands after this compaction
    // still resolves to the correct (now-shifted) array position, and a
    // hypothetical late frame for an already-flushed region resolves to a
    // negative `rel` and is dropped rather than corrupting the compacted
    // array.
    private func flushReady() {
        lock.lock()
        let ready = min(micSamples.count, sysSamples.count)
        guard ready > 0 else {
            lock.unlock()
            return
        }
        let micChunk = Array(micSamples[0..<ready])
        let sysChunk = Array(sysSamples[0..<ready])
        micSamples.removeFirst(ready)
        sysSamples.removeFirst(ready)
        baseOffset += ready
        lock.unlock()

        var interleaved = [Float]()
        interleaved.reserveCapacity(ready * 2)
        for i in 0..<ready {
            interleaved.append(micChunk[i])
            interleaved.append(sysChunk[i])
        }
        interleaved.withUnsafeBytes { FileHandle.standardOutput.write(Data($0)) }
    }

    func finishStreaming() {
        lock.lock()
        if didFinish {
            lock.unlock()
            return
        }
        didFinish = true
        lock.unlock()

        // Take the timer out from under `lock` before touching it — cancel()
        // and pumpQueue.sync below must never run while `lock` is held, or a
        // flushReady() tick already on pumpQueue (which itself takes `lock`)
        // could deadlock against us.
        lock.lock()
        let timer = pumpTimer
        pumpTimer = nil
        lock.unlock()

        // cancel() only stops FUTURE fires — it does not stop a tick that's
        // already executing or already queued on pumpQueue. Routing this
        // final flush through pumpQueue.sync (rather than calling flushReady()
        // directly on this thread) queues it behind any such in-flight tick,
        // so the serial queue's FIFO order guarantees our write is the LAST
        // one to hit stdout, keeping the stream's tail bytes in order.
        timer?.cancel()
        pumpQueue.sync { self.flushReady() }
    }

    func finishAndWrite() {
        lock.lock()
        if didFinish {
            lock.unlock()
            return
        }
        didFinish = true
        var mic = micSamples
        var sys = sysSamples
        lock.unlock()

        let frames = max(mic.count, sys.count)
        if mic.count < frames { mic.append(contentsOf: repeatElement(0, count: frames - mic.count)) }
        if sys.count < frames { sys.append(contentsOf: repeatElement(0, count: frames - sys.count)) }

        var interleaved = [Int16]()
        interleaved.reserveCapacity(frames * 2)
        for i in 0..<frames {
            interleaved.append(floatToI16(mic[i]))
            interleaved.append(floatToI16(sys[i]))
        }

        writeWav(interleaved, frames: frames)
        log("WROTE:\(outputPath ?? "?") frames=\(frames)")
    }

    private func floatToI16(_ f: Float) -> Int16 {
        let clamped = max(-1.0, min(1.0, f))
        return Int16((clamped * 32767.0).rounded())
    }

    private func writeWav(_ samples: [Int16], frames: Int) {
        guard let outputPath = outputPath else {
            log("ERROR: writeWav called without an outputPath")
            return
        }
        let channels = 2
        let bitsPerSample = 16
        let bytesPerSample = bitsPerSample / 8
        let dataSize = samples.count * bytesPerSample
        let byteRate = Int(targetRate) * channels * bytesPerSample
        let blockAlign = channels * bytesPerSample

        var header = Data(capacity: 44)
        func appendLE32(_ v: UInt32) { var x = v.littleEndian; header.append(Data(bytes: &x, count: 4)) }
        func appendLE16(_ v: UInt16) { var x = v.littleEndian; header.append(Data(bytes: &x, count: 2)) }

        header.append(contentsOf: Array("RIFF".utf8))
        appendLE32(UInt32(36 + dataSize))
        header.append(contentsOf: Array("WAVE".utf8))
        header.append(contentsOf: Array("fmt ".utf8))
        appendLE32(16)
        appendLE16(1)
        appendLE16(UInt16(channels))
        appendLE32(UInt32(targetRate))
        appendLE32(UInt32(byteRate))
        appendLE16(UInt16(blockAlign))
        appendLE16(UInt16(bitsPerSample))
        header.append(contentsOf: Array("data".utf8))
        appendLE32(UInt32(dataSize))

        var out = header
        // Apple platforms are little-endian, so the in-memory i16 bytes already
        // match the WAV sample byte order — no per-sample swap needed.
        samples.withUnsafeBytes { raw in
            out.append(raw.bindMemory(to: UInt8.self))
        }

        do {
            try out.write(to: URL(fileURLWithPath: outputPath))
        } catch {
            log("ERROR: failed to write WAV: \(error.localizedDescription)")
        }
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

// Synced-capture streaming: mic + system through ONE SCStream (shared clock),
// streamed as interleaved f32 (L=mic, R=system) to stdout continuously for the
// live app to consume. Checked before --synced-capture (WAV) below since it's
// the mode the running app actually uses; --synced-capture stays for offline
// inspection. Runs standalone — its own stop wiring flushes the final aligned
// prefix before exit, so it must be handled before the default modes' signal
// handlers (which just exit(0) without flushing).
if CommandLine.arguments.contains("--synced-capture-stream") {
    guard #available(macOS 15.0, *) else {
        log("ERROR: --synced-capture-stream requires macOS 15+")
        exit(1)
    }

    let syncedStream = SyncedCapture(streamToStdout: true)

    func finishSyncedStream() {
        syncedStream.finishStreaming()
        log("STATUS:stopped")
        exit(0)
    }

    // Same stop wiring as --synced-capture: dispatch sources (not C signal
    // handlers) so the final flush can touch the FileHandle safely; SIG_IGN
    // suppresses the default terminate-before-flush.
    signal(SIGINT, SIG_IGN)
    signal(SIGTERM, SIG_IGN)
    let sigintSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
    sigintSource.setEventHandler { finishSyncedStream() }
    sigintSource.resume()
    let sigtermSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
    sigtermSource.setEventHandler { finishSyncedStream() }
    sigtermSource.resume()

    Task {
        do {
            try await syncedStream.start()
        } catch {
            log("ERROR: \(error.localizedDescription)")
            exit(1)
        }
    }

    DispatchQueue.global(qos: .utility).async {
        _ = readLine()
        finishSyncedStream()
    }

    RunLoop.current.run()
}

// Synced-capture spike: mic + system through ONE SCStream (shared clock),
// written to a stereo WAV (L=mic, R=system) on stop. Runs standalone — its own
// stop wiring flushes the WAV before exit, so it must be handled before the
// default modes' signal handlers (which just exit(0) without flushing).
if let syncedIdx = CommandLine.arguments.firstIndex(of: "--synced-capture") {
    guard syncedIdx + 1 < CommandLine.arguments.count else {
        log("ERROR: --synced-capture requires an output path")
        exit(1)
    }
    let outputPath = CommandLine.arguments[syncedIdx + 1]

    guard #available(macOS 15.0, *) else {
        log("ERROR: --synced-capture requires macOS 15+")
        exit(1)
    }

    let synced = SyncedCapture(outputPath: outputPath)

    func finishSynced() {
        synced.finishAndWrite()
        log("STATUS:stopped")
        exit(0)
    }

    // Dispatch sources (not C signal handlers) so the flush path can touch the
    // filesystem safely; SIG_IGN suppresses the default terminate-before-flush.
    // SIGINT covers a terminal Ctrl-C; SIGTERM covers a parent-issued stop.
    signal(SIGINT, SIG_IGN)
    signal(SIGTERM, SIG_IGN)
    let sigintSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
    sigintSource.setEventHandler { finishSynced() }
    sigintSource.resume()
    let sigtermSource = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
    sigtermSource.setEventHandler { finishSynced() }
    sigtermSource.resume()

    Task {
        do {
            try await synced.start()
        } catch {
            log("ERROR: \(error.localizedDescription)")
            exit(1)
        }
    }

    DispatchQueue.global(qos: .utility).async {
        _ = readLine()
        finishSynced()
    }

    RunLoop.current.run()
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
