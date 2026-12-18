import Foundation

public struct Speed: Equatable, Sendable {
    /// Bytes per second.
    public var down: Double
    public var up: Double
    public static let zero = Speed(down: 0, up: 0)

    public init(down: Double, up: Double) {
        self.down = down
        self.up = up
    }
}

/// Turns successive counters into a speed.
public struct Meter: Sendable {
    private var last: (time: TimeInterval, link: UInt64, counters: Counters)?

    public init() {}

    /// `time` is from a clock that never goes back.
    public mutating func speed(of status: Status, at time: TimeInterval) -> Speed {
        guard status.state == .connected else {
            last = nil
            return .zero
        }
        defer { last = (time, status.links, status.counters) }
        // Counters start over with each link.
        guard let last, last.link == status.links, time > last.time,
            status.counters.rxBytes >= last.counters.rxBytes,
            status.counters.txBytes >= last.counters.txBytes
        else { return .zero }
        let seconds = time - last.time
        return Speed(
            down: Double(status.counters.rxBytes - last.counters.rxBytes) / seconds,
            up: Double(status.counters.txBytes - last.counters.txBytes) / seconds)
    }
}

public enum Format {
    public static func bytes(_ n: UInt64) -> String {
        n.formatted(.byteCount(style: .decimal))
    }

    /// Bits per second, as network speeds are usually given.
    public static func speed(_ bytesPerSecond: Double) -> String {
        let bits = bytesPerSecond * 8
        return switch bits {
        case ..<1_000: "0 kbit/s"
        case ..<1_000_000: "\(Int((bits / 1_000).rounded())) kbit/s"
        case ..<100_000_000: String(format: "%.1f Mbit/s", bits / 1_000_000)
        default: "\(Int((bits / 1_000_000).rounded())) Mbit/s"
        }
    }
}
