import Foundation
import os

/// Lock-protected fixed-capacity ring buffer safe to share between Core Audio
/// real-time callbacks and the Swift concurrency drain loop without `@unchecked Sendable`.
public final class SampleRingBuffer: Sendable {
    private struct Storage: Sendable {
        var samples: [Float]
        var readIndex: Int = 0
        var writeIndex: Int = 0
        var count: Int = 0

        init(capacity: Int) {
            self.samples = Array(repeating: 0, count: max(1, capacity))
        }
    }

    private let capacity: Int
    private let lock: OSAllocatedUnfairLock<Storage>

    public init(capacity: Int = 48_000 * 10) {
        let safeCapacity = max(1, capacity)
        self.capacity = safeCapacity
        self.lock = OSAllocatedUnfairLock(initialState: Storage(capacity: safeCapacity))
    }

    public func push(_ sample: Float) {
        lock.withLock { storage in
            storage.samples[storage.writeIndex] = sample
            storage.writeIndex = (storage.writeIndex + 1) % capacity
            if storage.count == capacity {
                storage.readIndex = (storage.readIndex + 1) % capacity
            } else {
                storage.count += 1
            }
        }
    }

    public func push(contentsOf source: [Float]) {
        guard !source.isEmpty else { return }
        lock.withLock { storage in
            for sample in source {
                storage.samples[storage.writeIndex] = sample
                storage.writeIndex = (storage.writeIndex + 1) % capacity
                if storage.count == capacity {
                    storage.readIndex = (storage.readIndex + 1) % capacity
                } else {
                    storage.count += 1
                }
            }
        }
    }

    public func push(buffer: UnsafeBufferPointer<Float>) {
        guard let base = buffer.baseAddress, buffer.count > 0 else { return }
        let n = buffer.count
        lock.withLockUnchecked { storage in
            for idx in 0..<n {
                storage.samples[storage.writeIndex] = base[idx]
                storage.writeIndex = (storage.writeIndex + 1) % capacity
                if storage.count == capacity {
                    storage.readIndex = (storage.readIndex + 1) % capacity
                } else {
                    storage.count += 1
                }
            }
        }
    }

    public func drainAll() -> [Float] {
        lock.withLock { storage in
            let available = storage.count
            guard available > 0 else { return [] }
            var out: [Float] = []
            out.reserveCapacity(available)
            let firstLen = min(available, capacity - storage.readIndex)
            out.append(contentsOf: storage.samples[storage.readIndex..<(storage.readIndex + firstLen)])
            let remaining = available - firstLen
            if remaining > 0 {
                out.append(contentsOf: storage.samples[0..<remaining])
            }
            storage.readIndex = (storage.readIndex + available) % capacity
            storage.count = 0
            return out
        }
    }

    public func reset() {
        lock.withLock { storage in
            storage.readIndex = 0
            storage.writeIndex = 0
            storage.count = 0
        }
    }

    public static func computeDBFS(samples: [Float]) -> Double {
        guard !samples.isEmpty else { return -96.0 }
        var sumSq: Double = 0.0
        for sample in samples {
            let v = Double(sample)
            sumSq += v * v
        }
        let rms = (sumSq / Double(samples.count)).squareRoot()
        guard rms > 1e-5 else { return -96.0 }
        let db = 20.0 * log10(rms)
        return max(-96.0, min(0.0, db))
    }

    public static func resampleLinear(
        _ input: [Float],
        from sourceRate: Double,
        to targetRate: Double
    ) -> [Float] {
        guard !input.isEmpty, sourceRate > 0, targetRate > 0 else { return [] }
        if abs(sourceRate - targetRate) < 1.0 {
            return input
        }
        let ratio = sourceRate / targetRate
        let outCount = max(1, Int((Double(input.count) / ratio).rounded(.down)))
        var output: [Float] = []
        output.reserveCapacity(outCount)
        let lastIndex = input.count - 1
        for i in 0..<outCount {
            let srcPos = Double(i) * ratio
            let idx = Int(srcPos)
            let nextIdx = min(idx + 1, lastIndex)
            let frac = Float(srcPos - Double(idx))
            let a = input[min(idx, lastIndex)]
            let b = input[nextIdx]
            output.append(a + (b - a) * frac)
        }
        return output
    }
}

/// Aligns asynchronous mic (left) and system (right) audio streams without
/// inserting periodic zero-padding on every callback jitter tick.
/// Excess frames stay queued for the next tick; silence padding is applied only
/// when one source stays empty past `stallWatermarkFrames` or on final flush.
public struct DualTrackMixer: Sendable {
    public private(set) var micQueue: [Float] = []
    public private(set) var sysQueue: [Float] = []
    public let stallWatermarkFrames: Int

    public init(stallWatermarkFrames: Int = 48_000 * 4 / 10) {
        self.stallWatermarkFrames = max(2, stallWatermarkFrames)
    }

    public mutating func reset() {
        micQueue.removeAll(keepingCapacity: false)
        sysQueue.removeAll(keepingCapacity: false)
    }

    public mutating func append(mic: [Float], sys: [Float]) {
        if !mic.isEmpty {
            micQueue.append(contentsOf: mic)
        }
        if !sys.isEmpty {
            sysQueue.append(contentsOf: sys)
        }
    }

    public mutating func drainTick(mode: CaptureMode) -> (left: [Float], right: [Float]) {
        switch mode {
        case .mic:
            guard !micQueue.isEmpty else { return ([], []) }
            let left = micQueue
            micQueue.removeAll(keepingCapacity: true)
            return (left, [])
        case .system:
            guard !sysQueue.isEmpty else { return ([], []) }
            let right = sysQueue
            sysQueue.removeAll(keepingCapacity: true)
            let left = Array(repeating: Float(0.0), count: right.count)
            return (left, right)
        case .both:
            let common = min(micQueue.count, sysQueue.count)
            if common > 0 {
                let left = Array(micQueue[0..<common])
                let right = Array(sysQueue[0..<common])
                micQueue.removeFirst(common)
                sysQueue.removeFirst(common)
                return (left, right)
            }
            if micQueue.isEmpty && sysQueue.count > stallWatermarkFrames {
                let drainCount = sysQueue.count - (stallWatermarkFrames / 2)
                let right = Array(sysQueue[0..<drainCount])
                sysQueue.removeFirst(drainCount)
                let left = Array(repeating: Float(0.0), count: drainCount)
                return (left, right)
            }
            if sysQueue.isEmpty && micQueue.count > stallWatermarkFrames {
                let drainCount = micQueue.count - (stallWatermarkFrames / 2)
                let left = Array(micQueue[0..<drainCount])
                micQueue.removeFirst(drainCount)
                let right = Array(repeating: Float(0.0), count: drainCount)
                return (left, right)
            }
            return ([], [])
        }
    }

    public mutating func flushFinal(mode: CaptureMode) -> (left: [Float], right: [Float]) {
        switch mode {
        case .mic, .system:
            return drainTick(mode: mode)
        case .both:
            let count = max(micQueue.count, sysQueue.count)
            guard count > 0 else { return ([], []) }
            var left = micQueue
            var right = sysQueue
            if left.count < count {
                left.append(contentsOf: repeatElement(Float(0.0), count: count - left.count))
            }
            if right.count < count {
                right.append(contentsOf: repeatElement(Float(0.0), count: count - right.count))
            }
            micQueue.removeAll(keepingCapacity: false)
            sysQueue.removeAll(keepingCapacity: false)
            return (left, right)
        }
    }
}
