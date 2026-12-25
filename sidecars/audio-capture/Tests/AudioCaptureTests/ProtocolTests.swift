import AudioCaptureCore
import Foundation
import Testing

@Suite("AudioCapture JSONL Protocol & State Machine")
struct ProtocolTests {
    @Test("Decodes check_permissions, start, and stop commands")
    func decodesAllCommands() throws {
        let check = try ProtocolCodec.decodeCommand(from: #"{"cmd":"check_permissions"}"#)
        #expect(check == .checkPermissions)

        let start = try ProtocolCodec.decodeCommand(
            from: #"{"cmd":"start","output_path":"/tmp/meeting.m4a","mode":"both"}"#
        )
        #expect(start == .start(outputPath: "/tmp/meeting.m4a", mode: .both))

        let startMic = try ProtocolCodec.decodeCommand(
            from: #"{"cmd":"start","output_path":"/tmp/mic.m4a","mode":"mic"}"#
        )
        #expect(startMic == .start(outputPath: "/tmp/mic.m4a", mode: .mic))

        let startSys = try ProtocolCodec.decodeCommand(
            from: #"{"cmd":"start","output_path":"/tmp/sys.m4a","mode":"system"}"#
        )
        #expect(startSys == .start(outputPath: "/tmp/sys.m4a", mode: .system))

        let stop = try ProtocolCodec.decodeCommand(from: #"{"cmd":"stop"}"#)
        #expect(stop == .stop)
    }

    @Test("Rejects empty and malformed command lines")
    func rejectsInvalidCommands() {
        #expect(throws: ProtocolError.emptyLine) {
            try ProtocolCodec.decodeCommand(from: "   \n")
        }
        #expect(throws: ProtocolError.self) {
            try ProtocolCodec.decodeCommand(from: #"{"cmd":"unknown"}"#)
        }
        #expect(throws: ProtocolError.self) {
            try ProtocolCodec.decodeCommand(from: "not-json")
        }
    }

    @Test("Encodes all event variants with expected JSONL field names")
    func encodesAllEvents() throws {
        let permLine = try ProtocolCodec.encodeEvent(
            .permissions(mic: .granted, systemAudio: .notDetermined)
        )
        let permObj = try #require(
            JSONSerialization.jsonObject(with: Data(permLine.utf8)) as? [String: Any]
        )
        #expect(permObj["event"] as? String == "permissions")
        #expect(permObj["mic"] as? String == "granted")
        #expect(permObj["system_audio"] as? String == "not_determined")

        let levelLine = try ProtocolCodec.encodeEvent(
            .level(micDb: -18.2, sysDb: -24.0, elapsedSec: 12.5)
        )
        let levelObj = try #require(
            JSONSerialization.jsonObject(with: Data(levelLine.utf8)) as? [String: Any]
        )
        #expect(levelObj["event"] as? String == "level")
        #expect(levelObj["mic_db"] as? Double == -18.2)
        #expect(levelObj["sys_db"] as? Double == -24.0)
        #expect(levelObj["elapsed_sec"] as? Double == 12.5)

        let stoppedLine = try ProtocolCodec.encodeEvent(
            .stopped(outputPath: "/tmp/meeting.m4a", durationSec: 120.4, channels: 2)
        )
        let stoppedObj = try #require(
            JSONSerialization.jsonObject(with: Data(stoppedLine.utf8)) as? [String: Any]
        )
        #expect(stoppedObj["event"] as? String == "stopped")
        #expect(stoppedObj["output_path"] as? String == "/tmp/meeting.m4a")
        #expect(stoppedObj["duration_sec"] as? Double == 120.4)
        #expect(stoppedObj["channels"] as? Int == 2)

        let errLine = try ProtocolCodec.encodeEvent(
            .error(code: .systemAudioDenied, message: "TCC denied")
        )
        let errObj = try #require(
            JSONSerialization.jsonObject(with: Data(errLine.utf8)) as? [String: Any]
        )
        #expect(errObj["event"] as? String == "error")
        #expect(errObj["code"] as? String == "system_audio_denied")
        #expect(errObj["message"] as? String == "TCC denied")
    }

    @Test("State machine enforces valid recording transitions and channel counts")
    func stateMachineTransitions() throws {
        var sm = RecorderStateMachine()
        #expect(!sm.isRecording)

        #expect(throws: RecorderStateMachine.TransitionError.notRecording) {
            try sm.stop()
        }
        #expect(throws: RecorderStateMachine.TransitionError.invalidOutputPath) {
            try sm.start(outputPath: "  ", mode: .both)
        }

        let t0 = Date(timeIntervalSince1970: 1_000)
        let channelsBoth = try sm.start(outputPath: "/tmp/a.m4a", mode: .both, at: t0)
        #expect(channelsBoth == 2)
        #expect(sm.isRecording)

        #expect(throws: RecorderStateMachine.TransitionError.alreadyRecording) {
            try sm.start(outputPath: "/tmp/b.m4a", mode: .mic, at: t0)
        }

        let t1 = Date(timeIntervalSince1970: 1_012.5)
        let summary = try sm.stop(at: t1)
        #expect(summary.outputPath == "/tmp/a.m4a")
        #expect(summary.channels == 2)
        #expect(summary.durationSec == 12.5)
        #expect(!sm.isRecording)

        let channelsMic = try sm.start(outputPath: "/tmp/m.m4a", mode: .mic, at: t1)
        #expect(channelsMic == 1)
        sm.rollbackToIdle()
        #expect(!sm.isRecording)

        let channelsSys = try sm.start(outputPath: "/tmp/s.m4a", mode: .system, at: t1)
        #expect(channelsSys == 2)
    }

    @Test("DualTrackMixer aligns uneven callbacks without spurious zero-padding")
    func dualTrackMixerAlignsUnevenTicksWithoutZeroPadding() {
        var mixer = DualTrackMixer(stallWatermarkFrames: 6)

        // Tick 1: mic produces 3 frames, system produces 2 -> emit 2 aligned pairs, keep mic[2] queued.
        mixer.append(mic: [1, 2, 3], sys: [10, 20])
        let tick1 = mixer.drainTick(mode: .both)
        #expect(tick1.left == [1, 2])
        #expect(tick1.right == [10, 20])
        #expect(mixer.micQueue == [3])
        #expect(mixer.sysQueue.isEmpty)

        // Tick 2: mic produces 1 frame, system produces 3 -> emit 2 aligned pairs, keep sys[2] queued.
        mixer.append(mic: [4], sys: [30, 40, 50])
        let tick2 = mixer.drainTick(mode: .both)
        #expect(tick2.left == [3, 4])
        #expect(tick2.right == [30, 40])
        #expect(mixer.micQueue.isEmpty)
        #expect(mixer.sysQueue == [50])

        // Tick 3: mic still empty, system below stall watermark -> emit nothing (no zero-padding).
        mixer.append(mic: [], sys: [60, 70])
        let tick3 = mixer.drainTick(mode: .both)
        #expect(tick3.left.isEmpty)
        #expect(tick3.right.isEmpty)

        // Final flush emits remaining tail once.
        let tail = mixer.flushFinal(mode: .both)
        #expect(tail.left == [0, 0, 0])
        #expect(tail.right == [50, 60, 70])

        // Stall watermark triggers only when one track is empty and the other exceeds watermark.
        mixer.append(mic: [], sys: [1, 2, 3, 4, 5, 6, 7])
        let stalled = mixer.drainTick(mode: .both)
        #expect(stalled.left == [0, 0, 0, 0])
        #expect(stalled.right == [1, 2, 3, 4])
        #expect(mixer.sysQueue == [5, 6, 7])
    }

    @Test("DualTrackMixer system mode writes silence on left and system audio on right")
    func dualTrackMixerSystemModeStereoLayout() {
        var mixer = DualTrackMixer()
        mixer.append(mic: [9, 9], sys: [0.25, -0.5, 0.75])
        let tick = mixer.drainTick(mode: .system)
        #expect(tick.left == [0.0, 0.0, 0.0])
        #expect(tick.right == [0.25, -0.5, 0.75])
    }

    @Test("SampleRingBuffer preserves order, drops oldest on overflow, computes dBFS, and resamples")
    func ringBufferAndDSP() {
        let ring = SampleRingBuffer(capacity: 4)
        ring.push(contentsOf: [0.1, 0.2, 0.3, 0.4, 0.5])
        let drained = ring.drainAll()
        #expect(drained == [0.2, 0.3, 0.4, 0.5])
        #expect(ring.drainAll().isEmpty)

        #expect(SampleRingBuffer.computeDBFS(samples: []) == -96.0)
        let fullScaleDb = SampleRingBuffer.computeDBFS(samples: [1.0, -1.0, 1.0, -1.0])
        #expect(abs(fullScaleDb - 0.0) < 0.01)

        let halfDb = SampleRingBuffer.computeDBFS(samples: [0.5, -0.5])
        #expect(abs(halfDb - (-6.02)) < 0.05)

        let resampled = SampleRingBuffer.resampleLinear([0.0, 1.0, 0.0, -1.0], from: 16_000, to: 32_000)
        #expect(resampled.count == 8)
    }
}
