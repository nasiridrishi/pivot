import Foundation

public enum Routing: String, Codable, CaseIterable, Sendable {
    case automatic, always, never
}

public enum LinkState: String, Codable, Sendable {
    case waiting, connecting, connected, retrying, disconnected
}

public struct Settings: Codable, Equatable, Sendable {
    public var routing: Routing
    public var autoConnect: Bool
    /// Whether tetherd switches to the steadiest connection by itself.
    public var autoSwitch: Bool?
    /// Whether tetherd also leaves a connection that is too slow.
    public var checkSpeed: Bool?
    /// The built-in interface the user put first.
    public var prefer: String?
}

/// One connection as `tetherd` measured it. Times are in microseconds.
public struct LinkReport: Codable, Equatable, Sendable, Identifiable {
    public var interface: String
    public var primary: Bool
    public var alive: Bool
    public var samples: UInt32
    public var lost: UInt32
    public var medianUs: UInt32?
    public var slowUs: UInt32?
    public var jitterUs: UInt32?
    /// Lower is better.
    public var costUs: UInt32?
    public var everyday: Everyday?
    /// Bits per second, if tetherd found the connection too slow to be of use.
    public var limitedBps: UInt64?

    public var id: String { interface }
}

public struct Recommendation: Codable, Equatable, Sendable {
    public var interface: String
    public var urgent: Bool
}

public struct Monitor: Codable, Equatable, Sendable {
    public struct Target: Codable, Equatable, Sendable {
        public var kind: String
        public var address: String
    }

    public var target: Target
    public var links: [LinkReport]
    public var recommendation: Recommendation?
    public var preferred: String?
    public var preferenceError: String?

    /// The links to list: those that answer, and the one in use even when it does not, since
    /// that is then why nothing loads.
    public var shown: [LinkReport] { links.filter { $0.alive || $0.primary } }
}

public struct Counters: Codable, Equatable, Sendable {
    public var rxBytes: UInt64
    public var txBytes: UInt64
    public var rxErrors: UInt64
    public var txDropped: UInt64
}

/// What `tetherd` answers. Fields the app does not use are left out.
public struct Status: Codable, Equatable, Sendable {
    public var state: LinkState
    /// Seconds since the Unix epoch.
    public var since: UInt64
    public var interface: String?
    /// The product name the phone gives over USB.
    public var phone: String?
    public var mediaUp: Bool
    public var links: UInt64
    public var lastError: String?
    public var counters: Counters
    public var version: String
    public var settings: Settings
    public var routing: Routing?
    public var routingError: String?
    public var monitor: Monitor?

    public static func decode(_ data: Data) throws -> Status {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Status.self, from: data)
    }
}
