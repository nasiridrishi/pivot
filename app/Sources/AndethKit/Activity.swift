/// A connection to public servers only, without the user's own target. Times are in
/// microseconds, to a server nearby.
public struct Everyday: Codable, Equatable, Sendable {
    public var typicalUs: UInt32
    /// Only one reply in twenty took longer.
    public var slowUs: UInt32
    public var jitterUs: UInt32
    public var samples: UInt32
    public var lost: UInt32

    public init(
        typicalUs: UInt32, slowUs: UInt32, jitterUs: UInt32, samples: UInt32, lost: UInt32
    ) {
        self.typicalUs = typicalUs
        self.slowUs = slowUs
        self.jitterUs = jitterUs
        self.samples = samples
        self.lost = lost
    }
}

/// What people use a connection for, each with its own needs.
public enum Activity: CaseIterable, Sendable {
    case browsing, gaming, streaming, calls

    /// The most that each rating from 5 down to 2 allows. Beyond the last is a 1.
    private typealias Limits = [Double]

    /// These are this app's own choices. The speed is known only of a connection that was found
    /// too slow.
    private var limits: (slowMs: Limits, jitterMs: Limits?, lostPercent: Limits) {
        switch self {
        case .browsing: ([100, 200, 400, 700], nil, [1, 3, 6, 12])
        case .gaming: ([40, 70, 110, 180], [8, 15, 30, 50], [0.5, 1.5, 3, 6])
        case .streaming: ([200, 400, 700, 900], nil, [2, 4, 8, 15])
        case .calls: ([100, 180, 300, 450], [20, 35, 60, 100], [1, 3, 6, 12])
        }
    }

    /// From 1 to 5. The worst of delay, jitter and loss decides, because a call that breaks up
    /// is no better for having a short delay.
    public func rating(of link: LinkReport) -> Int? {
        guard link.alive, let use = link.everyday, use.samples > 0 else { return nil }
        if link.limitedBps != nil, self != .gaming { return 1 }
        let limits = limits
        let lost = Double(use.lost) * 100 / Double(use.samples)
        var ratings = [
            Self.rate(Double(use.slowUs) / 1000, limits.slowMs),
            Self.rate(lost, limits.lostPercent),
        ]
        if let jitter = limits.jitterMs {
            ratings.append(Self.rate(Double(use.jitterUs) / 1000, jitter))
        }
        return ratings.min()
    }

    private static func rate(_ value: Double, _ limits: Limits) -> Int {
        5 - (limits.firstIndex { value <= $0 } ?? limits.count)
    }
}
