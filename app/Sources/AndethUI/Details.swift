import AndethKit
import AppKit
import SwiftUI

/// Everything known of one connection, for the card beside the panel.
struct Details: Equatable {
    var link: LinkReport
    var name: String
    var medium: Medium
    var facts: Facts
}

struct DetailsCard: View {
    let details: Details

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Image(systemName: details.medium.symbol)
                Text(details.name).font(.headline).lineLimit(1)
                Spacer()
                Text(state).foregroundStyle(.secondary)
            }
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 4) {
                ForEach(lines, id: \.label) { line in
                    GridRow {
                        Text(line.label).foregroundStyle(.secondary)
                        Text(line.value)
                            .monospacedDigit()
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    }
                }
            }
            if details.link.everyday != nil, details.link.alive {
                Divider()
                Grid(alignment: .leading, horizontalSpacing: 8, verticalSpacing: 4) {
                    ForEach(Activity.allCases, id: \.self) { activity in
                        GridRow {
                            Image(systemName: activity.symbol).foregroundStyle(.secondary)
                            Text(activity.title)
                            if let rating = activity.rating(of: details.link) {
                                Dots(rating: rating)
                                    .frame(maxWidth: .infinity, alignment: .trailing)
                            }
                        }
                    }
                }
            }
        }
        .font(.callout)
        .padding(14)
        .frame(width: 250)
        .modifier(GlassCard())
    }

    private var state: String {
        if !details.link.alive { return "Not answering" }
        if details.link.primary { return "In use" }
        return details.link.limitedBps == nil ? "Ready" : "Too slow"
    }

    private var lines: [(label: String, value: String)] {
        var lines: [(label: String, value: String)] = []
        let (link, facts) = (details.link, details.facts)
        if link.alive {
            if let use = link.everyday {
                let lost = Double(use.lost) / Double(max(use.samples, 1))
                lines.append(("Ping", "\(Advice.ms(use.typicalUs)) ms"))
                lines.append(("Slowest pings", "\(Advice.ms(use.slowUs)) ms"))
                lines.append(("Jitter", "\(Advice.ms(use.jitterUs)) ms"))
                lines.append(("Lost", lost.formatted(.percent.precision(.fractionLength(0...1)))))
            }
            if let typical = link.medianUs, let slow = link.slowUs {
                lines.append(("All servers", "\(Advice.ms(typical))–\(Advice.ms(slow)) ms"))
            } else {
                lines.append(("Ping", "Measuring"))
            }
            if let limited = link.limitedBps {
                lines.append(("Internet speed", Format.speed(Double(limited) / 8)))
            }
        }
        if let traffic = facts.traffic {
            lines.append(("Downloading", Format.speed(traffic.down)))
            lines.append(("Uploading", Format.speed(traffic.up)))
        }
        if let speed = facts.linkSpeed { lines.append(("Link speed", Format.speed(speed))) }
        if let signal = facts.signal { lines.append(("Signal", "\(signal) dBm")) }
        if let address = facts.address { lines.append(("Address", address)) }
        return lines
    }
}

private struct GlassCard: ViewModifier {
    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 20, style: .continuous)
        if #available(macOS 26, *) {
            content.glassEffect(.regular, in: shape)
        } else {
            content.background(.regularMaterial, in: shape)
        }
    }
}

/// Holds the card in a window of its own beside the panel. A popover would take the next click
/// for itself, and that click is meant for a connection.
struct DetailsAnchor: NSViewRepresentable {
    let details: Details

    func makeNSView(context: Context) -> DetailsAnchorView {
        DetailsAnchorView(card: DetailsCard(details: details))
    }

    func updateNSView(_ view: DetailsAnchorView, context: Context) {
        view.show(DetailsCard(details: details))
    }

    static func dismantleNSView(_ view: DetailsAnchorView, coordinator: ()) {
        view.close()
    }
}

final class DetailsAnchorView: NSView {
    private static let gap: CGFloat = 8
    private let host: NSHostingView<DetailsCard>
    private let card = NSPanel(
        contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered,
        defer: true)

    init(card content: DetailsCard) {
        host = NSHostingView(rootView: content)
        super.init(frame: .zero)
        card.contentView = host
        card.isOpaque = false
        card.backgroundColor = .clear
        card.hasShadow = true
        card.ignoresMouseEvents = true
        card.isReleasedWhenClosed = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("not made from a file")
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { close() } else { place() }
    }

    override func layout() {
        super.layout()
        place()
    }

    func show(_ content: DetailsCard) {
        host.rootView = content
        place()
    }

    func close() {
        card.parent?.removeChildWindow(card)
        card.orderOut(nil)
    }

    /// Level with the row, on whichever side of the panel has room.
    private func place() {
        guard let window, let screen = window.screen?.visibleFrame, bounds.height > 0 else {
            return
        }
        let size = host.fittingSize
        let row = window.convertToScreen(convert(bounds, to: nil))
        var origin = NSPoint(
            x: window.frame.minX - Self.gap - size.width, y: row.maxY - size.height)
        if origin.x < screen.minX { origin.x = window.frame.maxX + Self.gap }
        origin.y = max(origin.y, screen.minY + Self.gap)
        card.appearance = window.effectiveAppearance
        card.setFrame(NSRect(origin: origin, size: size), display: true)
        if card.parent == nil { window.addChildWindow(card, ordered: .above) }
    }
}
