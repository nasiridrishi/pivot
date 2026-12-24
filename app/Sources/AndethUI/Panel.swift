import AndethKit
import AppKit
import SwiftUI

/// A list of connections, like the Wi-Fi menu: a click on one makes the Mac use it, unless
/// Pivot is choosing by itself.
public struct Panel: View {
    @Bindable var model: Model
    @Environment(\.openSettings) private var openSettings

    public init(model: Model) {
        self.model = model
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            switch model.daemon {
            case .running(let status):
                connections(status)
                if let problem = problem(status) { Notice(text: problem, isWarning: true) }
            case .notRunning:
                Unavailable(title: "Pivot isn’t running", button: "Start") {
                    Task { await model.startDaemon() }
                }
            case .failed(let reason):
                Notice(text: reason, isWarning: true)
            case .unknown:
                ProgressView().controlSize(.small).frame(maxWidth: .infinity)
            }
            if let message = model.panelMessage { Notice(text: message, isWarning: false) }
            Divider()
            footer
        }
        .padding(10)
        .frame(width: 240)
        .background { WindowVisibility { model.panelIsVisible = $0 } }
        .onReceive(
            NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)
        ) { _ in
            Task { await model.refresh() }
        }
        .onDisappear {
            model.panelMessage = nil
            model.pointerLeft()
        }
    }

    @ViewBuilder
    private func connections(_ status: Status) -> some View {
        if let monitor = status.monitor, !monitor.shown.isEmpty {
            ActivityHeader(model: model)
            ForEach(monitor.shown) { link in
                ConnectionRow(model: model, link: link, monitor: monitor)
            }
        } else {
            Text(model.primary?.name ?? "No connection")
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
        }
    }

    private var footer: some View {
        HStack {
            Button {
                // A menu bar app is not active by itself, and its window would open behind.
                NSApp.activate()
                openSettings()
            } label: {
                Image(systemName: "gearshape")
            }
            .help("Settings")
            .accessibilityLabel("Settings")
            Spacer()
            Button {
                NSApp.terminate(nil)
            } label: {
                Image(systemName: "power")
            }
            .help("Quit Pivot")
            .accessibilityLabel("Quit")
        }
        .buttonStyle(.borderless)
        .padding(.horizontal, 8)
    }

    private func problem(_ status: Status) -> String? {
        if let error = status.monitor?.preferenceError { return Advice.problem(error) }
        if status.routingError != nil {
            return "macOS didn’t accept your choice. Diagnostics in Settings has the reason."
        }
        if status.state == .retrying {
            return "The phone’s link failed. Trying again."
        }
        if status.state == .connected && !status.mediaUp {
            return "The phone says its end is down."
        }
        return nil
    }
}

private struct ConnectionRow: View {
    let model: Model
    let link: LinkReport
    let monitor: Monitor

    var body: some View {
        Row(
            model: model,
            id: link.interface,
            action: model.choosesAutomatically
                ? nil : { if !link.primary { model.switchTo(link.interface) } }
        ) {
            ActivityColumns {
                ConnectionIcon(
                    symbol: model.medium(of: link.interface).symbol,
                    score: Advice.score(of: link),
                    inUse: link.primary,
                    moves: model.panelIsVisible
                )
                .accessibilityLabel(model.name(of: link.interface) + (link.primary ? ", in use" : ""))
            } column: { activity in
                if let rating = activity.rating(of: link) { Dots(rating: rating) }
            } mark: {
                mark
            }
        }
        .background {
            if model.hoveredRow == link.interface, let facts = model.facts {
                DetailsAnchor(
                    details: Details(
                        link: link, name: model.name(of: link.interface),
                        medium: model.medium(of: link.interface), facts: facts))
            }
        }
        .accessibilityValue(Advice.detail(link))
        .disabled(!link.alive || model.pendingSwitch != nil)
    }

    @ViewBuilder
    private var mark: some View {
        if model.pendingSwitch == link.interface {
            ProgressView().controlSize(.small)
        } else if monitor.recommendation?.interface == link.interface {
            Image(systemName: "star.fill")
                .foregroundStyle(.secondary)
                .accessibilityLabel("Steadier")
        }
    }
}

/// What a connection runs over, from green to red by its delay, with a ring around the one in
/// use. The colour is not the only sign of the delay: the card has the numbers.
private struct ConnectionIcon: View {
    let symbol: String
    /// From 0 for the worst to 1 for the best, or nil when there is nothing to show.
    let score: Double?
    let inUse: Bool
    let moves: Bool
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(color)
            .frame(width: 20)
            .background { if inUse { Ring(moves: moves) } }
    }

    private var color: Color {
        guard let score else { return .secondary }
        // Yellow and light green are hard to see on a light panel.
        return Color(
            hue: 0.33 * score, saturation: scheme == .dark ? 0.75 : 0.9,
            brightness: scheme == .dark ? 0.85 : 0.6)
    }
}

/// A light that runs around the connection in use. It stands still as a plain ring while the row
/// is disabled, and for those who asked macOS for less motion.
private struct Ring: View {
    let moves: Bool
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Group {
            if isEnabled && !reduceMotion {
                TimelineView(.animation(paused: !moves)) { context in
                    ZStack {
                        Circle().stroke(Color.primary.opacity(0.2), lineWidth: Self.width)
                        Circle()
                            .stroke(Self.light, lineWidth: Self.width)
                            .rotationEffect(.degrees(360 * Self.turn(at: context.date)))
                    }
                }
            } else {
                Circle().stroke(Color.primary.opacity(0.6), lineWidth: Self.width)
            }
        }
        .frame(width: 25, height: 25)
        .accessibilityHidden(true)
    }

    /// How far around the light is, from 0 to 1.
    private static func turn(at date: Date) -> Double {
        let seconds = 2.4
        return date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: seconds) / seconds
    }

    private static let width = 1.8
    private static let light = AngularGradient(
        stops: [
            .init(color: .primary.opacity(0), location: 0.1),
            .init(color: .primary.opacity(0.5), location: 0.6),
            .init(color: .primary, location: 0.97),
            .init(color: .primary.opacity(0), location: 1),
        ],
        center: .center)
}

/// Reports whether the window it is in can be seen. A closed panel may keep its views, and an
/// animation in them would go on drawing.
private struct WindowVisibility: NSViewRepresentable {
    let report: @MainActor (Bool) -> Void

    func makeNSView(context: Context) -> WindowVisibilityView {
        WindowVisibilityView(report: report)
    }

    func updateNSView(_ view: WindowVisibilityView, context: Context) {}
}

private final class WindowVisibilityView: NSView {
    private let report: @MainActor (Bool) -> Void

    init(report: @escaping @MainActor (Bool) -> Void) {
        self.report = report
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not made from a file")
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        let (center, name) = (
            NotificationCenter.default, NSWindow.didChangeOcclusionStateNotification
        )
        center.removeObserver(self, name: name, object: nil)
        if let window {
            center.addObserver(self, selector: #selector(check), name: name, object: window)
        }
        // SwiftUI is still drawing the panel here, and must not see the model change.
        Task { check() }
    }

    @objc private func check() {
        report(window?.occlusionState.contains(.visible) ?? false)
    }
}

/// The wand above the connections, and the icons above the dots.
private struct ActivityHeader: View {
    let model: Model

    var body: some View {
        ActivityColumns {
            AutomaticButton(model: model)
        } column: { activity in
            Image(systemName: activity.symbol)
                .font(.system(size: 14))
                .foregroundStyle(.secondary)
                .help(activity.title)
                .accessibilityHidden(true)
        } mark: {
            EmptyView()
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }
}

/// Turns Pivot's own choosing on and off: coloured when on, and as gray as the icons beside it
/// when off.
private struct AutomaticButton: View {
    let model: Model

    var body: some View {
        Button(action: model.toggleAutomatic) {
            Image(systemName: "wand.and.stars")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(
                    model.choosesAutomatically ? AnyShapeStyle(Self.blend) : AnyShapeStyle(.secondary))
                .frame(width: 26, height: 26)
                .contentShape(Circle())
                .background(
                    model.hoveredRow == Model.automaticRow ? Color.primary.opacity(0.1) : .clear,
                    in: Circle())
        }
        .buttonStyle(.plain)
        // Wider than its column, so that the wand stays above the middle of the icons.
        .padding(-3)
        .onHover { inside in
            if inside {
                model.pointer(entered: Model.automaticRow)
            } else if model.hoveredRow == Model.automaticRow {
                model.pointerLeft()
            }
        }
        .help(
            model.choosesAutomatically
                ? "Automatic is on. Pivot keeps you on the steadiest connection. Click to choose one yourself."
                : "Automatic is off. Click to let Pivot keep you on the steadiest connection.")
        .accessibilityLabel("Automatic")
        .accessibilityValue(model.choosesAutomatically ? "On" : "Off")
    }

    private static let blend = LinearGradient(
        colors: [
            Color(red: 0.2, green: 0.78, blue: 0.95), Color(red: 0.3, green: 0.5, blue: 1),
            Color(red: 0.66, green: 0.36, blue: 1),
        ],
        startPoint: .topLeading, endPoint: .bottomTrailing)
}

/// The columns that the header and the rows share. Their widths are fixed, so that the dots
/// stay under their icon whatever the mark is.
private struct ActivityColumns<Icon: View, Column: View, Mark: View>: View {
    @ViewBuilder let icon: Icon
    @ViewBuilder let column: (Activity) -> Column
    @ViewBuilder let mark: Mark

    var body: some View {
        HStack(spacing: 6) {
            icon
            Spacer(minLength: 0)
            ForEach(Activity.allCases, id: \.self) { activity in
                ZStack { column(activity) }.frame(width: 28)
            }
            ZStack { mark }.frame(width: 16)
        }
        // The same for every row, whether or not it has a mark.
        .frame(height: 18)
    }
}

struct Dots: View {
    /// From 1 to 5.
    let rating: Int

    var body: some View {
        HStack(spacing: 2) {
            ForEach(1...5, id: \.self) { place in
                Circle()
                    .fill(Color.primary.opacity(place <= rating ? 0.7 : 0.18))
                    .frame(width: 4, height: 4)
            }
        }
        .accessibilityHidden(true)
    }
}

/// One line of the list, lit while the pointer is over it.
private struct Row<Content: View>: View {
    let model: Model
    /// The interface.
    let id: String
    /// Nil for a row that cannot be clicked. A disabled button would be dimmed as well, like a
    /// connection that does not answer.
    let action: (() -> Void)?
    @ViewBuilder let content: Content
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Group {
            if let action {
                Button(action: action) { line }.buttonStyle(.plain)
            } else {
                line
                    .opacity(isEnabled ? 1 : 0.5)
                    .accessibilityElement(children: .combine)
            }
        }
        .onHover { inside in
            if inside {
                model.pointer(entered: id)
            } else if model.hoveredRow == id {
                model.pointerLeft()
            }
        }
        // A row that goes away under the pointer gets no hover event.
        .onDisappear {
            if model.hoveredRow == id { model.pointerLeft() }
        }
    }

    private var line: some View {
        content
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .contentShape(Rectangle())
            .background(
                model.hoveredRow == id ? Color.primary.opacity(0.08) : .clear,
                in: RoundedRectangle(cornerRadius: 11, style: .continuous))
    }
}

private struct Notice: View {
    let text: String
    let isWarning: Bool

    var body: some View {
        Label {
            Text(text).fixedSize(horizontal: false, vertical: true)
        } icon: {
            Image(systemName: isWarning ? "exclamationmark.triangle.fill" : "info.circle")
                .foregroundStyle(isWarning ? Color.orange : .secondary)
        }
        .font(.callout)
        .padding(.horizontal, 8)
    }
}

private struct Unavailable: View {
    let title: String
    let button: String
    let action: () -> Void

    var body: some View {
        HStack {
            Text(title).font(.headline)
            Spacer()
            Button(button, action: action)
        }
        .padding(.horizontal, 8)
    }
}

enum Advice {
    static func title(_ advice: Recommendation, name: String) -> String {
        advice.urgent
            ? "The connection in use has stopped answering. \(name) works."
            : "\(name) has been steadier for a while."
    }

    /// How good a connection is for remote work, judged by its slow replies: full at
    /// `best` and empty at `worst`, or when little gets through at all. The two ends are this app's own choice, set around the
    /// delays that links to another continent have, so that differences between them show.
    static func score(of link: LinkReport) -> Double? {
        guard link.alive, let slow = link.slowUs else { return nil }
        if link.limitedBps != nil { return 0 }
        let (best, worst) = (200_000.0, 700_000.0)
        return min(max((worst - Double(slow)) / (worst - best), 0), 1)
    }

    /// The numbers behind the colour and the dots, for those who hear the row.
    static func detail(_ link: LinkReport) -> String {
        guard link.alive else { return "Not answering" }
        guard let typical = link.medianUs, let slow = link.slowUs else { return "Measuring" }
        let lost = link.lost > 0 ? ", \(link.lost) of \(link.samples) lost" : ""
        let ratings = Activity.allCases.compactMap { activity in
            activity.rating(of: link).map { "\(activity.title): \($0) of 5" }
        }
        return (["\(ms(typical))–\(ms(slow)) ms\(lost)"] + ratings).joined(separator: "\n")
    }

    static func problem(_ error: String) -> String {
        error.contains("older")
            ? "Run pivot install again to switch between Ethernet and Wi-Fi."
            : "macOS didn’t accept the switch. Diagnostics in Settings has the reason."
    }

    static func ms(_ microseconds: UInt32) -> String {
        String((microseconds + 999) / 1000)
    }
}

extension Medium {
    var symbol: String {
        switch self {
        case .cable: "cable.connector"
        case .wifi: "wifi"
        case .phone: "smartphone"
        }
    }
}

extension Activity {
    var title: String {
        switch self {
        case .browsing: "Browsing"
        case .gaming: "Gaming"
        case .streaming: "Streaming"
        case .calls: "Video calls"
        }
    }

    var symbol: String {
        switch self {
        case .browsing: "macwindow.and.cursorarrow"
        case .gaming: "gamecontroller"
        case .streaming: "play.rectangle"
        case .calls: "person.crop.rectangle"
        }
    }
}

public enum Appearance {
    @MainActor public static func symbol(_ model: Model) -> String {
        guard let status = model.status else { return "exclamationmark.triangle" }
        if let advice = status.monitor?.recommendation {
            return advice.urgent ? "exclamationmark.triangle" : "arrow.triangle.swap"
        }
        if status.state == .retrying { return "exclamationmark.triangle" }
        return model.carriesInternet ? "personalhotspot" : "point.3.connected.trianglepath.dotted"
    }
}

/// What shows in the menu bar itself.
public struct MenuBarLabel: View {
    let model: Model

    public init(model: Model) {
        self.model = model
    }

    public var body: some View {
        if let speed = model.speedText {
            Image(systemName: model.symbol)
            Text(speed).monospacedDigit()
        } else {
            Image(systemName: model.symbol)
                .accessibilityLabel("Pivot")
        }
    }
}
