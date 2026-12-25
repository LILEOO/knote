import AudioCaptureCore
import Darwin
import Foundation
import os

private final class StdoutEmitter: Sendable {
    private let lock = OSAllocatedUnfairLock(initialState: ())

    func emit(_ event: Event) {
        guard let line = try? ProtocolCodec.encodeEvent(event) else { return }
        lock.withLock { _ in
            fputs(line, stdout)
            fputc(0x0A, stdout)
            fflush(stdout)
        }
    }
}

private func makeStdinLineStream() -> AsyncStream<String> {
    AsyncStream { continuation in
        let readerThread = Thread {
            while let line = readLine(strippingNewline: true) {
                continuation.yield(line)
            }
            continuation.finish()
        }
        readerThread.name = "dev.knote.app.stdin-reader"
        readerThread.start()
    }
}

@main
struct KnoteAudioCaptureCLI {
    static func main() async {
        let emitter = StdoutEmitter()
        let recorder = DualTrackRecorder { event in
            emitter.emit(event)
        }

        let lines = makeStdinLineStream()
        for await rawLine in lines {
            let trimmed = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty {
                continue
            }
            do {
                let command = try ProtocolCodec.decodeCommand(from: trimmed)
                await recorder.handle(command)
            } catch {
                emitter.emit(.error(code: .ioError, message: "invalid command JSON: \(error)"))
            }
        }

        await recorder.stopIfRecording()
    }
}
