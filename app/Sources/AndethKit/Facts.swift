import CoreWLAN
import Foundation

/// What macOS itself knows of a connection, as opposed to what `tetherd` measures.
public struct Facts: Equatable, Sendable {
    /// What the Mac is moving over it now. Not what it could carry.
    public var traffic: Speed?
    /// Bytes per second that the cable or the radio runs at.
    public var linkSpeed: Double?
    /// In dBm, for Wi-Fi.
    public var signal: Int?
    public var address: String?

    public init(
        traffic: Speed? = nil, linkSpeed: Double? = nil, signal: Int? = nil,
        address: String? = nil
    ) {
        self.traffic = traffic
        self.linkSpeed = linkSpeed
        self.signal = signal
        self.address = address
    }
}

/// Reads one interface again and again. Its first reading has no traffic, which takes two.
public struct FactsReader: Sendable {
    private let interface: String
    /// The phone's interface is a virtual one, and the speed macOS gives for it means nothing.
    private let isPhone: Bool
    private var last: (time: TimeInterval, received: UInt64, sent: UInt64)?

    public init(interface: String, isPhone: Bool) {
        self.interface = interface
        self.isPhone = isPhone
    }

    /// `time` is from a clock that never goes back.
    public mutating func read(at time: TimeInterval) -> Facts {
        var facts = Facts(address: Network.address(of: interface))
        if let data = Self.counters(of: interface) {
            facts.traffic = traffic(received: data.ifi_ibytes, sent: data.ifi_obytes, at: time)
            if !isPhone, data.ifi_baudrate > 0 {
                facts.linkSpeed = Double(data.ifi_baudrate) / 8
            }
        }
        // For Wi-Fi the counters hold another rate than the one macOS shows its users.
        if let wifi = CWWiFiClient.shared().interfaces()?.first(where: {
            $0.interfaceName == interface
        }) {
            facts.linkSpeed = wifi.transmitRate() > 0 ? wifi.transmitRate() * 1_000_000 / 8 : nil
            facts.signal = wifi.rssiValue() < 0 ? wifi.rssiValue() : nil
        }
        return facts
    }

    mutating func traffic(received: UInt64, sent: UInt64, at time: TimeInterval) -> Speed? {
        defer { last = (time, received, sent) }
        // Counters start over when an interface is made again.
        guard let last, time > last.time, received >= last.received, sent >= last.sent
        else { return nil }
        let seconds = time - last.time
        return Speed(
            down: Double(received - last.received) / seconds,
            up: Double(sent - last.sent) / seconds)
    }

    private static func counters(of interface: String) -> if_data64? {
        let index = if_nametoindex(interface)
        guard index > 0 else { return nil }
        var name = [
            CTL_NET, PF_LINK, NETLINK_GENERIC, IFMIB_IFDATA, Int32(index), IFDATA_GENERAL,
        ]
        var answer = ifmibdata()
        var size = MemoryLayout<ifmibdata>.size
        guard sysctl(&name, UInt32(name.count), &answer, &size, nil, 0) == 0 else { return nil }
        return answer.ifmd_data
    }
}
