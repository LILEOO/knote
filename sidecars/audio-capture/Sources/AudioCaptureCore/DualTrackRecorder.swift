import AVFoundation
import AudioToolbox
import CoreAudio
import Foundation
import os

private let targetSampleRate: Double = 48_000.0
private let drainIntervalNanoseconds: UInt64 = 100_000_000 // 100ms

private struct TapFormatInfo: Sendable {
    var sampleRate: Double
    var channelCount: Int
    var commonFormat: AudioCommonFormat
}

private enum AudioCommonFormat: Sendable {
    case float32
    case int16
    case int32
    case float64
    case unsupported
}

private final class RateBox: Sendable {
    private let lock: OSAllocatedUnfairLock<Double>
    init(_ rate: Double) { self.lock = OSAllocatedUnfairLock(initialState: rate) }
    func set(_ rate: Double) { lock.withLock { $0 = rate } }
    func get() -> Double { lock.withLock { $0 } }
}

@available(macOS 14.2, *)
private final class SystemAudioTapSession {
    private var tapID: AudioObjectID = kAudioObjectUnknown
    private var aggregateDeviceID: AudioObjectID = kAudioObjectUnknown
    private var ioProcID: AudioDeviceIOProcID?
    let sampleRate: Double

    init(buffer: SampleRingBuffer) throws {
        let tapDescription = CATapDescription()
        tapDescription.name = "Knote System Audio Tap"
        tapDescription.isMono = true
        tapDescription.isExclusive = true
        tapDescription.isMixdown = true
        tapDescription.isPrivate = true
        tapDescription.muteBehavior = .unmuted
        tapDescription.processes = []

        var createdTapID: AudioObjectID = kAudioObjectUnknown
        let tapStatus = AudioHardwareCreateProcessTap(tapDescription, &createdTapID)
        guard tapStatus == noErr, createdTapID != kAudioObjectUnknown else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(tapStatus),
                userInfo: [NSLocalizedDescriptionKey: "AudioHardwareCreateProcessTap failed (\(tapStatus))"]
            )
        }
        self.tapID = createdTapID

        let tapUID = try Self.readStringProperty(
            objectID: createdTapID,
            selector: kAudioTapPropertyUID
        )
        let asbd = try Self.readTapFormat(tapID: createdTapID)
        self.sampleRate = asbd.mSampleRate > 0 ? asbd.mSampleRate : targetSampleRate
        let formatInfo = Self.classifyFormat(asbd)

        let subTapDict: [String: Any] = [
            kAudioSubTapUIDKey: tapUID,
            kAudioSubTapDriftCompensationKey: true,
        ]
        let aggregateDesc: [String: Any] = [
            kAudioAggregateDeviceNameKey: "Knote Process Tap Device",
            kAudioAggregateDeviceUIDKey: "dev.knote.app.tap.\(UUID().uuidString)",
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceTapAutoStartKey: false,
            kAudioAggregateDeviceTapListKey: [subTapDict],
        ]

        var createdAggID: AudioObjectID = kAudioObjectUnknown
        let aggStatus = AudioHardwareCreateAggregateDevice(aggregateDesc as CFDictionary, &createdAggID)
        guard aggStatus == noErr, createdAggID != kAudioObjectUnknown else {
            AudioHardwareDestroyProcessTap(createdTapID)
            self.tapID = kAudioObjectUnknown
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(aggStatus),
                userInfo: [NSLocalizedDescriptionKey: "AudioHardwareCreateAggregateDevice failed (\(aggStatus))"]
            )
        }
        self.aggregateDeviceID = createdAggID

        var createdProcID: AudioDeviceIOProcID?
        let queue = DispatchQueue(label: "dev.knote.app.system-audio-io", qos: .userInteractive)
        let procStatus = AudioDeviceCreateIOProcIDWithBlock(&createdProcID, createdAggID, queue) {
            _, inInputData, _, _, _ in
            Self.ingest(audioBufferList: inInputData, format: formatInfo, into: buffer)
        }
        guard procStatus == noErr, let validProcID = createdProcID else {
            AudioHardwareDestroyAggregateDevice(createdAggID)
            AudioHardwareDestroyProcessTap(createdTapID)
            self.aggregateDeviceID = kAudioObjectUnknown
            self.tapID = kAudioObjectUnknown
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(procStatus),
                userInfo: [NSLocalizedDescriptionKey: "AudioDeviceCreateIOProcIDWithBlock failed (\(procStatus))"]
            )
        }
        self.ioProcID = validProcID

        let startStatus = AudioDeviceStart(createdAggID, validProcID)
        guard startStatus == noErr else {
            self.stop()
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(startStatus),
                userInfo: [NSLocalizedDescriptionKey: "AudioDeviceStart failed (\(startStatus))"]
            )
        }
    }

    func stop() {
        if let procID = ioProcID, aggregateDeviceID != kAudioObjectUnknown {
            AudioDeviceStop(aggregateDeviceID, procID)
            AudioDeviceDestroyIOProcID(aggregateDeviceID, procID)
            ioProcID = nil
        }
        if aggregateDeviceID != kAudioObjectUnknown {
            AudioHardwareDestroyAggregateDevice(aggregateDeviceID)
            aggregateDeviceID = kAudioObjectUnknown
        }
        if tapID != kAudioObjectUnknown {
            AudioHardwareDestroyProcessTap(tapID)
            tapID = kAudioObjectUnknown
        }
    }

    private static func classifyFormat(_ asbd: AudioStreamBasicDescription) -> TapFormatInfo {
        let isFloat = (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0
        let channels = max(1, Int(asbd.mChannelsPerFrame))
        let common: AudioCommonFormat
        if isFloat && asbd.mBitsPerChannel == 32 {
            common = .float32
        } else if isFloat && asbd.mBitsPerChannel == 64 {
            common = .float64
        } else if !isFloat && asbd.mBitsPerChannel == 16 {
            common = .int16
        } else if !isFloat && asbd.mBitsPerChannel == 32 {
            common = .int32
        } else {
            common = .unsupported
        }
        return TapFormatInfo(
            sampleRate: asbd.mSampleRate > 0 ? asbd.mSampleRate : targetSampleRate,
            channelCount: channels,
            commonFormat: common
        )
    }

    private static func ingest(
        audioBufferList: UnsafePointer<AudioBufferList>,
        format: TapFormatInfo,
        into ring: SampleRingBuffer
    ) {
        let abl = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: audioBufferList))
        guard let first = abl.first, let rawData = first.mData, first.mDataByteSize > 0 else {
            return
        }
        let channels = max(1, Int(first.mNumberChannels > 0 ? first.mNumberChannels : UInt32(format.channelCount)))
        let byteCount = Int(first.mDataByteSize)

        switch format.commonFormat {
        case .float32:
            let sampleCount = byteCount / MemoryLayout<Float>.size
            let ptr = rawData.bindMemory(to: Float.self, capacity: sampleCount)
            if channels == 1 {
                ring.push(buffer: UnsafeBufferPointer(start: ptr, count: sampleCount))
            } else {
                let frameCount = sampleCount / channels
                for f in 0..<frameCount {
                    var sum: Float = 0
                    for c in 0..<channels { sum += ptr[f * channels + c] }
                    ring.push(sum / Float(channels))
                }
            }
        case .float64:
            let sampleCount = byteCount / MemoryLayout<Double>.size
            let ptr = rawData.bindMemory(to: Double.self, capacity: sampleCount)
            let frameCount = sampleCount / channels
            for f in 0..<frameCount {
                var sum: Double = 0
                for c in 0..<channels { sum += ptr[f * channels + c] }
                ring.push(Float(sum / Double(channels)))
            }
        case .int16:
            let sampleCount = byteCount / MemoryLayout<Int16>.size
            let ptr = rawData.bindMemory(to: Int16.self, capacity: sampleCount)
            let scale = Float(Int16.max)
            let frameCount = sampleCount / channels
            for f in 0..<frameCount {
                var sum: Float = 0
                for c in 0..<channels { sum += Float(ptr[f * channels + c]) / scale }
                ring.push(sum / Float(channels))
            }
        case .int32:
            let sampleCount = byteCount / MemoryLayout<Int32>.size
            let ptr = rawData.bindMemory(to: Int32.self, capacity: sampleCount)
            let scale = Float(Int32.max)
            let frameCount = sampleCount / channels
            for f in 0..<frameCount {
                var sum: Float = 0
                for c in 0..<channels { sum += Float(ptr[f * channels + c]) / scale }
                ring.push(sum / Float(channels))
            }
        case .unsupported:
            break
        }
    }

    private static func readTapFormat(tapID: AudioObjectID) throws -> AudioStreamBasicDescription {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioTapPropertyFormat,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var asbd = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
        let status = AudioObjectGetPropertyData(tapID, &address, 0, nil, &size, &asbd)
        guard status == noErr else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to read tap ASBD (\(status))"]
            )
        }
        return asbd
    }

    private static func readStringProperty(
        objectID: AudioObjectID,
        selector: AudioObjectPropertySelector
    ) throws -> String {
        var address = AudioObjectPropertyAddress(
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var cfString: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        let status = AudioObjectGetPropertyData(objectID, &address, 0, nil, &size, &cfString)
        guard status == noErr, let retained = cfString?.takeRetainedValue() else {
            throw NSError(
                domain: NSOSStatusErrorDomain,
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "Failed to read CoreAudio string property (\(status))"]
            )
        }
        return retained as String
    }
}

public actor DualTrackRecorder {
    private let emitEvent: @Sendable (Event) -> Void
    private var stateMachine = RecorderStateMachine()
    private let micBuffer = SampleRingBuffer(capacity: 48_000 * 10)
    private let sysBuffer = SampleRingBuffer(capacity: 48_000 * 10)
    private var mixer = DualTrackMixer()
    private let micSampleRate = RateBox(targetSampleRate)
    private var sysSampleRate: Double = targetSampleRate
    private var systemAudioState: PermissionState

    private var audioFile: AVAudioFile?
    private var audioEngine: AVAudioEngine?
    private var tapCleanup: (() -> Void)?
    private var drainTask: Task<Void, Never>?
    private var framesWritten: AVAudioFramePosition = 0
    private var startedAt: Date = Date()

    public init(emitEvent: @escaping @Sendable (Event) -> Void) {
        self.emitEvent = emitEvent
        if #available(macOS 14.2, *) {
            self.systemAudioState = .notDetermined
        } else {
            self.systemAudioState = .denied
        }
    }

    public func handle(_ command: Command) async {
        switch command {
        case .checkPermissions:
            emitEvent(currentPermissionsEvent())
        case let .start(outputPath, mode):
            await startRecording(outputPath: outputPath, mode: mode)
        case .stop:
            await stopRecording(emitErrorIfIdle: true)
        }
    }

    public func stopIfRecording() async {
        if stateMachine.isRecording {
            await stopRecording(emitErrorIfIdle: false)
        }
    }

    public func currentPermissionsEvent() -> Event {
        let micStatus: PermissionState = switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized: .granted
        case .denied, .restricted: .denied
        case .notDetermined: .notDetermined
        @unknown default: .notDetermined
        }
        return .permissions(mic: micStatus, systemAudio: systemAudioState)
    }

    private func startRecording(outputPath: String, mode: CaptureMode) async {
        let channels: Int
        do {
            channels = try stateMachine.start(outputPath: outputPath, mode: mode, at: Date())
        } catch .alreadyRecording {
            emitEvent(.error(code: .ioError, message: "recording is already active"))
            return
        } catch .invalidOutputPath {
            emitEvent(.error(code: .ioError, message: "output_path must not be empty"))
            return
        } catch {
            emitEvent(.error(code: .ioError, message: "unable to start recorder"))
            return
        }

        if mode.usesMicrophone {
            let micOk = await ensureMicrophoneAuthorized()
            if !micOk {
                stateMachine.rollbackToIdle()
                emitEvent(.error(
                    code: .microphoneDenied,
                    message: "microphone TCC permission denied for Knote.app"
                ))
                return
            }
        }

        if mode.usesSystemAudio {
            guard #available(macOS 14.2, *) else {
                systemAudioState = .denied
                stateMachine.rollbackToIdle()
                emitEvent(.error(
                    code: .systemAudioDenied,
                    message: "Core Audio Process Tap requires macOS 14.2 or newer"
                ))
                return
            }
        }

        let outputURL = URL(fileURLWithPath: outputPath)
        do {
            try FileManager.default.createDirectory(
                at: outputURL.deletingLastPathComponent(),
                withIntermediateDirectories: true
            )
            let settings: [String: Any] = [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: targetSampleRate,
                AVNumberOfChannelsKey: channels,
                AVEncoderBitRateKey: channels == 2 ? 128_000 : 64_000,
            ]
            audioFile = try AVAudioFile(
                forWriting: outputURL,
                settings: settings,
                commonFormat: .pcmFormatFloat32,
                interleaved: false
            )
        } catch {
            stateMachine.rollbackToIdle()
            emitEvent(.error(code: .ioError, message: "failed to create output m4a: \(error.localizedDescription)"))
            return
        }

        micBuffer.reset()
        sysBuffer.reset()
        mixer.reset()
        framesWritten = 0
        startedAt = Date()

        if mode.usesMicrophone {
            do {
                try startMicrophoneCapture()
            } catch {
                await cleanupSources()
                audioFile = nil
                stateMachine.rollbackToIdle()
                emitEvent(.error(
                    code: .microphoneDenied,
                    message: "failed to start microphone capture: \(error.localizedDescription)"
                ))
                return
            }
        }

        if mode.usesSystemAudio {
            if #available(macOS 14.2, *) {
                do {
                    let session = try SystemAudioTapSession(buffer: sysBuffer)
                    sysSampleRate = session.sampleRate
                    systemAudioState = .granted
                    tapCleanup = { session.stop() }
                } catch {
                    systemAudioState = .denied
                    await cleanupSources()
                    audioFile = nil
                    stateMachine.rollbackToIdle()
                    emitEvent(.error(
                        code: .systemAudioDenied,
                        message: "system audio capture failed: \(error.localizedDescription)"
                    ))
                    return
                }
            }
        }

        drainTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: drainIntervalNanoseconds)
                guard !Task.isCancelled, let self else { break }
                await self.flushAndEmitLevel(mode: mode, channels: channels, finalFlush: false)
            }
        }
    }

    private func ensureMicrophoneAuthorized() async -> Bool {
        switch AVCaptureDevice.authorizationStatus(for: .audio) {
        case .authorized:
            return true
        case .denied, .restricted:
            return false
        case .notDetermined:
            return await AVCaptureDevice.requestAccess(for: .audio)
        @unknown default:
            return false
        }
    }

    private func startMicrophoneCapture() throws {
        let engine = AVAudioEngine()
        let inputNode = engine.inputNode
        let format = inputNode.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else {
            throw NSError(
                domain: "KnoteAudioCapture",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "no active microphone input format"]
            )
        }
        micSampleRate.set(format.sampleRate)
        let buffer = self.micBuffer
        inputNode.installTap(onBus: 0, bufferSize: 2048, format: format) { pcmBuffer, _ in
            guard let channelData = pcmBuffer.floatChannelData else { return }
            let frameCount = Int(pcmBuffer.frameLength)
            let channelCount = Int(pcmBuffer.format.channelCount)
            guard frameCount > 0, channelCount > 0 else { return }
            if channelCount == 1 {
                buffer.push(buffer: UnsafeBufferPointer(start: channelData[0], count: frameCount))
            } else {
                for f in 0..<frameCount {
                    var sum: Float = 0
                    for c in 0..<channelCount { sum += channelData[c][f] }
                    buffer.push(sum / Float(channelCount))
                }
            }
        }
        engine.prepare()
        try engine.start()
        self.audioEngine = engine
    }

    private func flushAndEmitLevel(mode: CaptureMode, channels: Int, finalFlush: Bool) {
        let rawMic = mode.usesMicrophone ? micBuffer.drainAll() : []
        let rawSys = mode.usesSystemAudio ? sysBuffer.drainAll() : []

        let micResampled = SampleRingBuffer.resampleLinear(
            rawMic,
            from: micSampleRate.get(),
            to: targetSampleRate
        )
        let sysResampled = SampleRingBuffer.resampleLinear(
            rawSys,
            from: sysSampleRate,
            to: targetSampleRate
        )

        let micDb = SampleRingBuffer.computeDBFS(samples: micResampled)
        let sysDb = SampleRingBuffer.computeDBFS(samples: sysResampled)

        mixer.append(mic: micResampled, sys: sysResampled)
        let aligned = finalFlush ? mixer.flushFinal(mode: mode) : mixer.drainTick(mode: mode)
        let frameCount = aligned.left.count

        if frameCount > 0, let file = audioFile,
           let format = AVAudioFormat(
               commonFormat: .pcmFormatFloat32,
               sampleRate: targetSampleRate,
               channels: AVAudioChannelCount(channels),
               interleaved: false
           ),
           let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frameCount)),
           let channelData = buffer.floatChannelData
        {
            buffer.frameLength = AVAudioFrameCount(frameCount)
            switch mode {
            case .both, .system:
                for i in 0..<frameCount {
                    channelData[0][i] = aligned.left[i]
                    channelData[1][i] = aligned.right[i]
                }
            case .mic:
                for i in 0..<frameCount {
                    channelData[0][i] = aligned.left[i]
                }
            }
            do {
                try file.write(from: buffer)
                framesWritten += AVAudioFramePosition(frameCount)
            } catch {
                emitEvent(.error(code: .ioError, message: "failed to write audio buffer: \(error.localizedDescription)"))
            }
        }

        let elapsed = max(0.0, Date().timeIntervalSince(startedAt))
        emitEvent(.level(micDb: micDb, sysDb: sysDb, elapsedSec: elapsed))
    }

    private func cleanupSources() async {
        drainTask?.cancel()
        if let task = drainTask {
            _ = await task.value
            drainTask = nil
        }
        if let engine = audioEngine {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
            audioEngine = nil
        }
        if let cleanup = tapCleanup {
            cleanup()
            tapCleanup = nil
        }
    }

    private func stopRecording(emitErrorIfIdle: Bool) async {
        guard case let .recording(_, mode, channels, _) = stateMachine.state else {
            if emitErrorIfIdle {
                emitEvent(.error(code: .ioError, message: "no active recording to stop"))
            }
            return
        }

        await cleanupSources()
        flushAndEmitLevel(mode: mode, channels: channels, finalFlush: true)
        audioFile = nil

        guard let summary = try? stateMachine.stop(at: Date()) else {
            return
        }
        let durationFromFrames = Double(framesWritten) / targetSampleRate
        let durationSec = framesWritten > 0 ? durationFromFrames : summary.durationSec
        emitEvent(.stopped(
            outputPath: summary.outputPath,
            durationSec: durationSec,
            channels: summary.channels
        ))
    }
}
