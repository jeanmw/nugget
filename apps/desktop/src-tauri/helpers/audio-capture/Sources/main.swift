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
        log("STATUS:capturing")

        // Diagnostic only: ScreenCaptureKit delivers audio buffers continuously
        // once the tap is live (silence included), so the absence of ANY buffer
        // within 5s means the tap is dead despite startCapture succeeding. We
        // only log it — never block or exit — so this changes no capture
        // behavior; promoting it into a readiness gate/fallback is a follow-up.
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

        receivedFirstBuffer = true

        var dataPointer: UnsafeMutablePointer<Int8>?
        var lengthAtOffset: Int = 0
        let status = CMBlockBufferGetDataPointer(blockBuffer, atOffset: 0, lengthAtOffsetOut: &lengthAtOffset, totalLengthOut: nil, dataPointerOut: &dataPointer)

        guard status == kCMBlockBufferNoErr, let ptr = dataPointer else { return }

        // ScreenCaptureKit delivers f32 PCM — write raw bytes to stdout
        let data = Data(bytes: ptr, count: lengthAtOffset)
        FileHandle.standardOutput.write(data)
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

let capture = AudioCapture()

// Handle SIGTERM / SIGPIPE gracefully
signal(SIGTERM) { _ in
    log("STATUS:stopped (SIGTERM)")
    exit(0)
}
signal(SIGPIPE) { _ in
    exit(0)
}

// Start capture
Task {
    do {
        try await capture.start()
    } catch {
        log("ERROR: \(error.localizedDescription)")
        exit(1)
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
