import AndethKit
import AppKit
import SwiftUI

/// A list of connections, like the Wi-Fi menu: a click on one makes the Mac use it.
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
        .padding(8)
        .frame(width: 240)
        .onReceive(
            NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)
        ) { _ in
            Task { await model.refresh() }
        }
        .onDisappear {
            model.panelMessage = nil
            model.hoveredRow = nil
        }
    }

    @ViewBuilder
    private func connections(_ status: Status) -> some View {
        if let monitor = status.monitor, !monitor.links.isEmpty {
            ForEach(monitor.links) { link in
                ConnectionRow(model: model, link: link, monitor: monitor)
            }
            Divider()
            Row(
                model: model,
                id: "",
                isBusy: false,
                help: "Pivot keeps you on the steadiest connection",
                action: model.toggleAutomatic
            ) {
                Image(systemName: "wand.and.stars").foregroundStyle(.secondary)
                Text("Automatic")
                Spacer()
                if model.choosesAutomatically {
                    Image(systemName: "checkmark").accessibilityLabel("On")
                }
            }
        } else {
            Text(model.primary?.name ?? "No connection")
                .padding(.horizontal, 6)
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
        .padding(.horizontal, 6)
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
            isBusy: model.pendingSwitch == link.interface,
            help: Advice.detail(link),
            action: { if !link.primary { model.switchTo(link.interface) } }
        ) {
            Text(model.name(of: link.interface)).lineLimit(1)
            Spacer()
            if monitor.recommendation?.interface == link.interface {
                Image(systemName: "star.fill")
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Steadier")
            }
            if link.primary {
                Image(systemName: "checkmark").accessibilityLabel("In use")
            }
        }
        .background(Belt(score: Advice.score(of: link), length: Advice.length(of: link)))
        .accessibilityValue(Advice.detail(link))
        .disabled(!link.alive || model.pendingSwitch != nil)
    }
}

/// One line of the list, lit while the pointer is over it.
private struct Row<Content: View>: View {
    let model: Model
    /// The interface, or "" for the automatic row.
    let id: String
    let isBusy: Bool
    let help: String
    let action: () -> Void
    @ViewBuilder let content: Content

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                content
                if isBusy { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 6)
            .padding(.vertical, 5)
            .contentShape(Rectangle())
            .background(
                model.hoveredRow == id ? Color.primary.opacity(0.08) : .clear,
                in: RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .onHover { inside in
            if inside {
                model.hoveredRow = id
            } else if model.hoveredRow == id {
                model.hoveredRow = nil
            }
        }
        .help(help)
    }
}

/// A pane of tinted glass behind a row. Its length is in proportion to the delay, as a ping
/// time is: half as long means half the delay. Its colour, from green to red, says the same
/// on a finer scale, so that the colour is never the only sign.
private struct Belt: View {
    /// From 0 for the worst to 1 for the best, or nil when there is nothing to show.
    let score: Double?
    /// The share of the row to cover.
    let length: Double

    var body: some View {
        GeometryReader { row in
            if let score {
                let tint = Color(hue: 0.33 * score, saturation: 0.85, brightness: 0.9)
                let pane = RoundedRectangle(cornerRadius: 6, style: .continuous)
                pane.fill(tint.opacity(0.11))
                    .overlay(
                        pane.strokeBorder(
                            LinearGradient(
                                colors: [.white.opacity(0.5), .white.opacity(0)],
                                startPoint: .top, endPoint: .center),
                            lineWidth: 1)
                    )
                    .overlay(pane.strokeBorder(tint.opacity(0.28), lineWidth: 0.5))
                    .frame(width: max(row.size.width * length, 14))
            }
        }
        .accessibilityHidden(true)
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
        .padding(.horizontal, 6)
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
        .padding(.horizontal, 6)
    }
}

enum Advice {
    static func title(_ advice: Recommendation, name: String) -> String {
        advice.urgent
            ? "The connection in use has stopped answering. \(name) works."
            : "\(name) has been steadier for a while."
    }

    /// How good a connection is for remote work, judged by its slow replies: full at
    /// `best` and empty at `worst`. The two ends are this app's own choice, set around the
    /// delays that links to another continent have, so that differences between them show.
    static func score(of link: LinkReport) -> Double? {
        guard link.alive, let slow = link.slowUs else { return nil }
        let (best, worst) = (200_000.0, 700_000.0)
        return min(max((worst - Double(slow)) / (worst - best), 0), 1)
    }

    /// The slow replies as a share of `full`, so that lengths compare as the delays do.
    static func length(of link: LinkReport) -> Double {
        let full = 1_000_000.0
        return min(Double(link.slowUs ?? 0) / full, 1)
    }

    /// The numbers behind the belt, for the row's tooltip.
    static func detail(_ link: LinkReport) -> String {
        guard link.alive else { return "Not answering" }
        guard let typical = link.medianUs, let slow = link.slowUs else { return "Measuring" }
        let lost = link.lost > 0 ? ", \(link.lost) of \(link.samples) lost" : ""
        return "\(ms(typical))–\(ms(slow)) ms to \(target)\(lost)"
    }

    static let target = "your VMs"

    static func problem(_ error: String) -> String {
        error.contains("older")
            ? "Run tether install again to switch between Ethernet and Wi-Fi."
            : "macOS didn’t accept the switch. Diagnostics in Settings has the reason."
    }

    private static func ms(_ microseconds: UInt32) -> String {
        String((microseconds + 999) / 1000)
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
