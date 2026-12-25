import Foundation

public enum CaptureMode: String, Codable, Sendable, Equatable {
    case both
    case mic
    case system

    public var channelCount: Int {
        switch self {
        // System-only recordings stay 2-channel stereo (L = silence, R = system)
        // so downstream AudioSlicer labels them strictly as "对方" without guessing.
        case .both, .system: 2
        case .mic: 1
        }
    }

    public var usesMicrophone: Bool {
        self == .both || self == .mic
    }

    public var usesSystemAudio: Bool {
        self == .both || self == .system
    }
}

public enum PermissionState: String, Codable, Sendable, Equatable {
    case granted
    case denied
    case notDetermined = "not_determined"
}

public enum CaptureErrorCode: String, Codable, Sendable, Equatable {
    case microphoneDenied = "microphone_denied"
    case systemAudioDenied = "system_audio_denied"
    case ioError = "io_error"
}

public enum Command: Sendable, Equatable, Codable {
    case checkPermissions
    case start(outputPath: String, mode: CaptureMode)
    case stop

    private enum CodingKeys: String, CodingKey {
        case cmd
        case outputPath = "output_path"
        case mode
    }

    private enum CommandName: String, Codable {
        case checkPermissions = "check_permissions"
        case start
        case stop
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let cmd = try container.decode(CommandName.self, forKey: .cmd)
        switch cmd {
        case .checkPermissions:
            self = .checkPermissions
        case .start:
            let outputPath = try container.decode(String.self, forKey: .outputPath)
            let mode = try container.decode(CaptureMode.self, forKey: .mode)
            self = .start(outputPath: outputPath, mode: mode)
        case .stop:
            self = .stop
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .checkPermissions:
            try container.encode(CommandName.checkPermissions, forKey: .cmd)
        case let .start(outputPath, mode):
            try container.encode(CommandName.start, forKey: .cmd)
            try container.encode(outputPath, forKey: .outputPath)
            try container.encode(mode, forKey: .mode)
        case .stop:
            try container.encode(CommandName.stop, forKey: .cmd)
        }
    }
}

public enum Event: Sendable, Equatable, Codable {
    case permissions(mic: PermissionState, systemAudio: PermissionState)
    case level(micDb: Double, sysDb: Double, elapsedSec: Double)
    case stopped(outputPath: String, durationSec: Double, channels: Int)
    case error(code: CaptureErrorCode, message: String)

    private enum CodingKeys: String, CodingKey {
        case event
        case mic
        case systemAudio = "system_audio"
        case micDb = "mic_db"
        case sysDb = "sys_db"
        case elapsedSec = "elapsed_sec"
        case outputPath = "output_path"
        case durationSec = "duration_sec"
        case channels
        case code
        case message
    }

    private enum EventName: String, Codable {
        case permissions
        case level
        case stopped
        case error
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let name = try container.decode(EventName.self, forKey: .event)
        switch name {
        case .permissions:
            let mic = try container.decode(PermissionState.self, forKey: .mic)
            let systemAudio = try container.decode(PermissionState.self, forKey: .systemAudio)
            self = .permissions(mic: mic, systemAudio: systemAudio)
        case .level:
            let micDb = try container.decode(Double.self, forKey: .micDb)
            let sysDb = try container.decode(Double.self, forKey: .sysDb)
            let elapsedSec = try container.decode(Double.self, forKey: .elapsedSec)
            self = .level(micDb: micDb, sysDb: sysDb, elapsedSec: elapsedSec)
        case .stopped:
            let outputPath = try container.decode(String.self, forKey: .outputPath)
            let durationSec = try container.decode(Double.self, forKey: .durationSec)
            let channels = try container.decode(Int.self, forKey: .channels)
            self = .stopped(outputPath: outputPath, durationSec: durationSec, channels: channels)
        case .error:
            let code = try container.decode(CaptureErrorCode.self, forKey: .code)
            let message = try container.decode(String.self, forKey: .message)
            self = .error(code: code, message: message)
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case let .permissions(mic, systemAudio):
            try container.encode(EventName.permissions, forKey: .event)
            try container.encode(mic, forKey: .mic)
            try container.encode(systemAudio, forKey: .systemAudio)
        case let .level(micDb, sysDb, elapsedSec):
            try container.encode(EventName.level, forKey: .event)
            try container.encode(micDb, forKey: .micDb)
            try container.encode(sysDb, forKey: .sysDb)
            try container.encode(elapsedSec, forKey: .elapsedSec)
        case let .stopped(outputPath, durationSec, channels):
            try container.encode(EventName.stopped, forKey: .event)
            try container.encode(outputPath, forKey: .outputPath)
            try container.encode(durationSec, forKey: .durationSec)
            try container.encode(channels, forKey: .channels)
        case let .error(code, message):
            try container.encode(EventName.error, forKey: .event)
            try container.encode(code, forKey: .code)
            try container.encode(message, forKey: .message)
        }
    }
}

public enum ProtocolError: Error, Sendable, Equatable {
    case emptyLine
    case invalidUTF8
    case malformedJSON(String)
}

public enum ProtocolCodec {
    public static func decodeCommand(from line: String) throws(ProtocolError) -> Command {
        let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw .emptyLine
        }
        guard let data = trimmed.data(using: .utf8) else {
            throw .invalidUTF8
        }
        do {
            return try JSONDecoder().decode(Command.self, from: data)
        } catch {
            throw .malformedJSON(error.localizedDescription)
        }
    }

    public static func encodeEvent(_ event: Event) throws -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let data = try encoder.encode(event)
        guard let line = String(data: data, encoding: .utf8) else {
            throw ProtocolError.invalidUTF8
        }
        return line
    }
}

public struct RecorderStateMachine: Sendable, Equatable {
    public enum State: Sendable, Equatable {
        case idle
        case recording(outputPath: String, mode: CaptureMode, channels: Int, startedAt: Date)
    }

    public enum TransitionError: Error, Sendable, Equatable {
        case alreadyRecording
        case notRecording
        case invalidOutputPath
    }

    public private(set) var state: State = .idle

    public init() {}

    public var isRecording: Bool {
        if case .recording = state { return true }
        return false
    }

    @discardableResult
    public mutating func start(
        outputPath: String,
        mode: CaptureMode,
        at date: Date = Date()
    ) throws(TransitionError) -> Int {
        guard case .idle = state else {
            throw .alreadyRecording
        }
        let trimmed = outputPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw .invalidOutputPath
        }
        let channels = mode.channelCount
        state = .recording(outputPath: trimmed, mode: mode, channels: channels, startedAt: date)
        return channels
    }

    public mutating func rollbackToIdle() {
        state = .idle
    }

    public mutating func stop(
        at date: Date = Date()
    ) throws(TransitionError) -> (outputPath: String, mode: CaptureMode, channels: Int, durationSec: Double) {
        guard case let .recording(outputPath, mode, channels, startedAt) = state else {
            throw .notRecording
        }
        state = .idle
        let elapsed = max(0.0, date.timeIntervalSince(startedAt))
        return (outputPath, mode, channels, elapsed)
    }
}
