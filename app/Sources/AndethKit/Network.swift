import Foundation
import SystemConfiguration

public struct PrimaryInterface: Equatable, Sendable {
    public var device: String
    /// As System Settings calls it, if it does.
    public var name: String

    public init(device: String, name: String) {
        self.device = device
        self.name = name
    }
}

/// What a connection runs over.
public enum Medium: Equatable, Sendable {
    case cable, wifi, phone

    /// `type` is the one SystemConfiguration gives. It calls a tethered iPhone Ethernet, so only
    /// the name tells that one from a cable.
    init(type: String?, name: String) {
        if type == kSCNetworkInterfaceTypeIEEE80211 as String {
            self = .wifi
        } else if name.hasPrefix("iPhone") || name.hasPrefix("iPad") {
            self = .phone
        } else {
            self = .cable
        }
    }
}

public enum Network {
    /// A USB product name made fit to show: "SAMSUNG_Android" becomes "Samsung Android".
    /// Short capitals are left alone, since they are mostly abbreviations.
    public static func tidy(product: String) -> String {
        product.split(whereSeparator: { $0 == "_" || $0 == " " })
            .map { word in
                word.count > 4 && word == word.uppercased() ? word.capitalized : String(word)
            }
            .joined(separator: " ")
    }

    /// The interface macOS sends default traffic through. Looking up a name is slow, so one that
    /// is known is kept.
    public static func primary(knowing known: PrimaryInterface? = nil) -> PrimaryInterface? {
        guard
            let value = SCDynamicStoreCopyValue(nil, "State:/Network/Global/IPv4" as CFString)
                as? [String: Any],
            let device = value[kSCDynamicStorePropNetPrimaryInterface as String] as? String
        else { return nil }
        if let known, known.device == device { return known }
        return PrimaryInterface(device: device, name: name(of: device))
    }

    public static func address(of interface: String) -> String? {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0 else { return nil }
        defer { freeifaddrs(list) }
        for entry in sequence(first: list, next: { $0?.pointee.ifa_next }) {
            guard let entry = entry?.pointee, let address = entry.ifa_addr,
                address.pointee.sa_family == UInt8(AF_INET),
                String(cString: entry.ifa_name) == interface
            else { continue }
            var text = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            let result = getnameinfo(
                address, socklen_t(address.pointee.sa_len), &text, socklen_t(text.count), nil, 0,
                NI_NUMERICHOST)
            if result == 0 {
                let length = text.firstIndex(of: 0) ?? text.count
                return String(decoding: text[..<length].map(UInt8.init(bitPattern:)), as: UTF8.self)
            }
        }
        return nil
    }

    /// Slow: it asks macOS for every interface.
    public static func name(of device: String) -> String {
        if device.hasPrefix("utun") || device.hasPrefix("ppp") { return "VPN" }
        return describe(device).name
    }

    /// Slow: it asks macOS for every interface.
    public static func describe(_ device: String) -> (name: String, medium: Medium) {
        let interfaces = SCNetworkInterfaceCopyAll() as? [SCNetworkInterface] ?? []
        let match = interfaces.first { SCNetworkInterfaceGetBSDName($0) as String? == device }
        let name = match.flatMap { SCNetworkInterfaceGetLocalizedDisplayName($0) as String? }
        let type = match.flatMap { SCNetworkInterfaceGetInterfaceType($0) as String? }
        return (name ?? device, Medium(type: type, name: name ?? device))
    }
}
