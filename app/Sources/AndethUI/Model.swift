import AndethKit
import AppKit
import Observation
import ServiceManagement
import UserNotifications

public enum Daemon: Equatable, Sendable {
    case unknown
    case running(Status)
    case notRunning
    case failed(String)
}

@MainActor @Observable
public final class Model {
    public var daemon = Daemon.unknown
    public var speed = Speed.zero
    public var primary: PrimaryInterface?
    public var address: String?
    /// The menu bar item reads only these two. Redrawing it is costly, and it would follow every
    /// counter if it read the status.
    private(set) var symbol = "cable.connector.slash"
    private(set) var speedText: String?
    /// A choice that `tetherd` has not confirmed yet.
    var pendingRouting: Routing?
    var pendingConnection: Bool?
    /// The connection a click asked for, until macOS uses it.
    var pendingSwitch: String?
    /// The view's own state cannot hold this: its macro needs Xcode, and this builds without.
    private(set) var hoveredRow: String?
    /// Whether any of the panel's window can be seen, so that nothing moves in a closed one.
    var panelIsVisible = false
    /// What macOS says of the connection whose card is open, or nil when none is.
    private(set) var facts: Facts?
    /// Each shows only in the window whose control caused it.
    var panelMessage: String?
    var settingsMessage: String?

    var showsSpeed = UserDefaults.standard.bool(forKey: "showsSpeed") {
        didSet {
            UserDefaults.standard.set(showsSpeed, forKey: "showsSpeed")
            updateMenuBar()
        }
    }
    var notifies = UserDefaults.standard.bool(forKey: "notifies") {
        didSet {
            UserDefaults.standard.set(notifies, forKey: "notifies")
            Task { await checkNotifications() }
        }
    }
    var notificationsBlocked = false
    var opensAtLogin = SMAppService.mainApp.status == .enabled

    private let client: Client
    private var meter = Meter()
    /// Filled in while a view is drawn, which must not look like a change to the view.
    @ObservationIgnored private var known: [String: (name: String, medium: Medium)] = [:]
    @ObservationIgnored private var announced: Recommendation?
    /// The connection macOS was last seen using, to tell a switch tetherd made by itself.
    @ObservationIgnored private var inUse: String?
    @ObservationIgnored private var reading: Task<Void, Never>?

    public init(client: Client = Client()) {
        self.client = client
    }

    public var status: Status? {
        if case .running(let s) = daemon { s } else { nil }
    }

    var carriesInternet: Bool {
        guard let interface = status?.interface else { return false }
        return primary?.device == interface
    }

    var routing: Routing { pendingRouting ?? status?.settings.routing ?? .automatic }

    var wantsConnection: Bool {
        pendingConnection ?? (status.map { $0.state != .disconnected } ?? false)
    }

    public func poll() async {
        while !Task.isCancelled {
            await refresh()
            // Only the panel and the settings can be the key window, and only while they show.
            let watched = showsSpeed || NSApp?.keyWindow != nil
            try? await Task.sleep(for: .seconds(watched ? 1 : 3))
        }
    }

    func refresh() async {
        apply(await ask(.status))
    }

    func choose(_ routing: Routing) {
        pendingRouting = routing
        run(.setRouting(routing)) { self.pendingRouting = nil }
    }

    func setConnected(_ on: Bool) {
        pendingConnection = on
        run(on ? .connect : .disconnect) {
            // `tetherd` answers before it has finished.
            try? await Task.sleep(for: .milliseconds(800))
            self.pendingConnection = nil
        }
    }

    func setAutoConnect(_ on: Bool) {
        run(.setAutoConnect(on)) {}
    }

    func setWatchLinks(_ on: Bool) {
        run(.setWatchLinks(on)) {}
    }

    /// What the settings window's field holds until it is submitted.
    var hostDraft = ""

    func showHost() {
        hostDraft = status?.settings.importantHost ?? ""
    }

    func saveHost() {
        let host = hostDraft.trimmingCharacters(in: .whitespaces)
        run(.setImportantHost(host.isEmpty ? nil : host)) { self.showHost() }
    }

    /// What `hoveredRow` holds for the wand. No interface has an empty name.
    static let automaticRow = ""

    /// `row` is an interface or `automaticRow`.
    func pointer(entered row: String) {
        pointerLeft()
        hoveredRow = row
        guard row != Self.automaticRow else { return }
        reading = Task {
            var reader = FactsReader(interface: row, isPhone: row == status?.interface)
            // The first reading comes before the wait, so that the card opens with the traffic.
            _ = reader.read(at: ProcessInfo.processInfo.systemUptime)
            var wait = Duration.milliseconds(500)
            while (try? await Task.sleep(for: wait)) != nil {
                facts = reader.read(at: ProcessInfo.processInfo.systemUptime)
                wait = .seconds(1)
            }
        }
    }

    func pointerLeft() {
        reading?.cancel()
        reading = nil
        hoveredRow = nil
        facts = nil
    }

    func switchTo(_ interface: String) {
        change(to: interface, with: .switchTo(interface))
    }

    /// Turns tetherd's own choosing on or off. Off keeps the connection in use.
    func toggleAutomatic() {
        run(.setAutoSwitch(!choosesAutomatically)) {}
    }

    /// Whether tetherd keeps choosing the steadiest connection, and not the user.
    var choosesAutomatically: Bool {
        status?.settings.autoSwitch ?? false
    }

    /// One switch at a time: each stalls open connections for a few seconds.
    private func change(to target: String, with request: Request) {
        guard pendingSwitch == nil else { return }
        pendingSwitch = target
        // A switch the user asked for needs no notification.
        inUse = target
        run(request) {
            // macOS follows within a few seconds, or not at all.
            for _ in 0..<12 {
                try? await Task.sleep(for: .milliseconds(500))
                await self.refresh()
                if self.primary?.device == target { break }
            }
            self.pendingSwitch = nil
        }
    }

    /// What System Settings calls a connection, or the phone's own name for the tethered one.
    func name(of interface: String) -> String {
        if interface == status?.interface {
            let name = status?.phone.map(Network.tidy(product:)) ?? ""
            return name.isEmpty ? "Phone" : name
        }
        return describe(interface).name
    }

    func medium(of interface: String) -> Medium {
        interface == status?.interface ? .phone : describe(interface).medium
    }

    private func describe(_ interface: String) -> (name: String, medium: Medium) {
        if let known = known[interface] { return known }
        let found = Network.describe(interface)
        known[interface] = found
        return found
    }

    func setOpensAtLogin(_ on: Bool) {
        do {
            if on {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
            settingsMessage = nil
        } catch {
            settingsMessage = "macOS did not change the login item: \(error.localizedDescription)"
        }
        opensAtLogin = SMAppService.mainApp.status == .enabled
    }

    func startDaemon() async {
        let result = await Command.run(
            URL(filePath: "/bin/launchctl"), ["kickstart", "gui/\(getuid())/\(Places.agent)"])
        panelMessage = result == nil ? "Pivot is not installed. Run pivot install in Terminal." : nil
        try? await Task.sleep(for: .seconds(1))
        await refresh()
    }

    func copyDiagnostics(
        reportingIn place: ReferenceWritableKeyPath<Model, String?>
    ) async {
        // Exits with failure when it has problems to report, so the text matters, not the code.
        guard
            let text = await Command.run(Places.command, ["diagnose", "--json"], anyStatus: true),
            !text.isEmpty
        else {
            self[keyPath: place] = "Diagnostics could not be collected."
            return
        }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        let copied = "Diagnostics copied. They contain network addresses."
        self[keyPath: place] = copied
        try? await Task.sleep(for: .seconds(5))
        if self[keyPath: place] == copied { self[keyPath: place] = nil }
    }

    private func run(_ request: Request, then finish: @escaping @MainActor () async -> Void) {
        Task {
            apply(await ask(request))
            await finish()
            await refresh()
        }
    }

    private func ask(_ request: Request) async -> Daemon {
        let client = client
        return await Task.detached {
            do {
                return .running(try client.send(request))
            } catch ClientError.notRunning {
                return .notRunning
            } catch ClientError.unreadable {
                return .failed("This app and its background service are different versions. Run pivot install again.")
            } catch ClientError.system(let code) {
                return .failed("The background service did not answer: \(String(cString: strerror(code)))")
            } catch {
                return .failed(error.localizedDescription)
            }
        }.value
    }

    private func apply(_ new: Daemon) {
        let before = status
        // Observers run on every write, whether or not the value changed.
        set(\.daemon, new)
        set(
            \.speed,
            status.map { meter.speed(of: $0, at: ProcessInfo.processInfo.systemUptime) } ?? .zero)
        set(\.primary, Network.primary(knowing: primary))
        set(\.address, status?.interface.flatMap(Network.address))
        updateMenuBar()
        if let before, let status, notifies { announce(from: before.state, to: status.state) }
        let using = status?.monitor?.links.first(where: \.primary)?.interface
        if let using, using != inUse {
            if inUse != nil, choosesAutomatically, notifies {
                notify("Switched to \(name(of: using))")
            }
            inUse = using
        }
        let advice = status?.monitor?.recommendation
        if advice != announced {
            announced = advice
            if let advice, notifies { notify(Advice.title(advice, name: name(of: advice.interface))) }
        }
    }

    private func updateMenuBar() {
        set(\.symbol, Appearance.symbol(self))
        let shown = showsSpeed && status?.state == .connected
        set(\.speedText, shown ? Format.speed(speed.down) : nil)
    }

    private func set<T: Equatable>(_ path: ReferenceWritableKeyPath<Model, T>, _ value: T) {
        if self[keyPath: path] != value { self[keyPath: path] = value }
    }

    private func announce(from old: LinkState, to new: LinkState) {
        switch (old, new) {
        case (_, _) where old == new: return
        case (_, .connected): notify("Phone connected")
        case (.connected, _): notify("Phone disconnected")
        default: return
        }
    }

    /// macOS asks only once. After a refusal only System Settings can allow it, so the choice
    /// stays on and takes effect when the permission comes.
    func checkNotifications() async {
        guard notifies else {
            notificationsBlocked = false
            return
        }
        let center = UNUserNotificationCenter.current()
        var permission = await center.notificationSettings().authorizationStatus
        if permission == .notDetermined {
            _ = try? await center.requestAuthorization(options: [.alert])
            permission = await center.notificationSettings().authorizationStatus
        }
        notificationsBlocked = notifies && permission == .denied
    }

    func openNotificationSettings() {
        guard let identifier = Bundle.main.bundleIdentifier,
            let page = URL(
                string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension"
                    + "?id=\(identifier)")
        else { return }
        NSWorkspace.shared.open(page)
    }

    private func notify(_ title: String) {
        let content = UNMutableNotificationContent()
        content.title = title
        let request = UNNotificationRequest(
            identifier: "link", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request)
    }
}

enum Command {
    /// What it printed, or nil if it failed. Arguments are never passed through a shell.
    static func run(_ program: URL, _ arguments: [String], anyStatus: Bool = false) async
        -> String?
    {
        await Task.detached {
            let process = Process()
            let output = Pipe()
            process.executableURL = program
            process.arguments = arguments
            process.standardInput = FileHandle.nullDevice
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            guard (try? process.run()) != nil else { return nil }
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            guard anyStatus || process.terminationStatus == 0 else { return nil }
            return String(decoding: data, as: UTF8.self)
        }.value
    }
}
