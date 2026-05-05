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

// `import Cocoa` (needed transitively for ScreenCaptureKit run-loop
// integration) silently bootstraps an NSApplication on first access,
// which by default registers this CLI process as a regular dock-visible
// app. Without this line, every active session pops a second Nugget
// icon next to the parent app's icon in the Dock.
//
// `.accessory` hides the dock icon + suppresses cmd-tab presence
// without breaking ScreenCaptureKit. We tried `.prohibited` first
// (more restrictive) — it produced the same dock-hiding but silently
// disabled system audio capture: SCStream still reported "capturing"
// but the audio sample callback delivered only the mic side, never
// system output. Apple's docs don't call this out, but ScreenCaptureKit
// appears to require at least `.accessory` to access the system
// audio tap.
NSApp.setActivationPolicy(.accessory)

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
