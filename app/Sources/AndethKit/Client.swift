import Foundation

public enum Request: Equatable, Sendable {
    case status, connect, disconnect
    case setRouting(Routing)
    case setAutoConnect(Bool)
    case setWatchLinks(Bool)
    case setAutoSwitch(Bool)
    /// A host name or an IPv4 address, or nil for what `tetherd` finds itself.
    case setImportantHost(String?)
    /// An interface name. Only names that `tetherd` reported are sent.
    case switchTo(String)

    /// One line of JSON, as `tetherd` expects it.
    public var line: String {
        switch self {
        case .status: #""status""# + "\n"
        case .connect: #""connect""# + "\n"
        case .disconnect: #""disconnect""# + "\n"
        case .setRouting(let r): #"{"set_routing":"\#(r.rawValue)"}"# + "\n"
        case .setAutoConnect(let on): #"{"set_auto_connect":\#(on)}"# + "\n"
        case .setWatchLinks(let on): #"{"set_watch_links":\#(on)}"# + "\n"
        case .setAutoSwitch(let on): #"{"set_auto_switch":\#(on)}"# + "\n"
        case .setImportantHost(nil): #"{"set_important_host":null}"# + "\n"
        case .setImportantHost(let host?):
            // What is left of a host name needs no escaping, and `tetherd` checks it again.
            #"{"set_important_host":"\#(host.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "-") })"}"#
                + "\n"
        case .switchTo(let interface):
            // Interface names are letters and digits, so this needs no escaping.
            #"{"switch_to":"\#(interface.filter { $0.isLetter || $0.isNumber })"}"# + "\n"
        }
    }
}

public enum ClientError: Error, Equatable {
    case notRunning
    /// It answered with something this version of the app cannot read.
    case unreadable
    case system(Int32)
}

/// Talks to `tetherd` over its per-user socket.
public struct Client: Sendable {
    private static let timeout = timeval(tv_sec: 2, tv_usec: 0)
    private static let longest = 64 * 1024

    public let path: String

    public init(path: String = Client.defaultPath) {
        self.path = path
    }

    public static var defaultPath: String {
        ProcessInfo.processInfo.environment["ANDETH_SOCKET"]
            ?? Places.support.appending(path: "tetherd.sock").path
    }

    /// Blocks for at most a few seconds.
    public func send(_ request: Request) throws -> Status {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw ClientError.system(errno) }
        defer { close(fd) }
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        var timeout = Self.timeout
        for option in [SO_RCVTIMEO, SO_SNDTIMEO] {
            setsockopt(fd, SOL_SOCKET, option, &timeout, socklen_t(MemoryLayout<timeval>.size))
        }
        try connect(fd)
        try write(fd, Array(request.line.utf8))
        let reply = try read(fd)
        guard let status = try? Status.decode(reply) else { throw ClientError.unreadable }
        return status
    }

    private func connect(_ fd: Int32) throws {
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
            throw ClientError.system(ENAMETOOLONG)
        }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else {
            throw [ENOENT, ECONNREFUSED].contains(errno)
                ? ClientError.notRunning : ClientError.system(errno)
        }
    }

    private func write(_ fd: Int32, _ bytes: [UInt8]) throws {
        var sent = 0
        while sent < bytes.count {
            let n = bytes[sent...].withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
            if n < 0 && errno == EINTR { continue }
            guard n > 0 else { throw ClientError.system(errno) }
            sent += n
        }
    }

    private func read(_ fd: Int32) throws -> Data {
        var data = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        while data.count < Self.longest {
            let n = Darwin.read(fd, &chunk, chunk.count)
            if n < 0 && errno == EINTR { continue }
            guard n >= 0 else { throw ClientError.system(errno) }
            if n == 0 { break }
            data.append(contentsOf: chunk[..<n])
            if data.last == UInt8(ascii: "\n") { break }
        }
        return data
    }
}

public enum Places {
    public static var support: URL { library("Application Support/andeth") }
    public static var daemonLog: URL { library("Logs/andeth/tetherd.log") }
    public static var helperLog: URL { URL(filePath: "/Library/Logs/andeth/helper.log") }
    public static var command: URL { support.appending(path: "bin/pivot") }
    public static let agent = "local.andeth.tetherd"

    private static func library(_ path: String) -> URL {
        FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/\(path)")
    }
}
