import AndethKit
import AppKit
import SwiftUI

public struct SettingsView: View {
    @Bindable var model: Model

    public init(model: Model) {
        self.model = model
    }

    public var body: some View {
        Form {
            Section {
                Toggle(
                    "Open at login",
                    isOn: Binding(
                        get: { model.opensAtLogin }, set: { model.setOpensAtLogin($0) }))
            }
            Section {
                Toggle(
                    isOn: Binding(
                        get: { model.status?.settings.checkSpeed ?? true },
                        set: { model.setCheckSpeed($0) })
                ) {
                    Text("Leave connections that are too slow")
                    Text(
                        "While Pivot chooses by itself. If little is getting through, it downloads "
                            + "about 64 KB to see whether the connection is slow.")
                }
                .disabled(model.status == nil)
            }
            Section("Phone") {
                Toggle(
                    "USB tethering",
                    isOn: Binding(get: { model.wantsConnection }, set: { model.setConnected($0) })
                )
                .disabled(model.status == nil || model.pendingConnection != nil)
                Toggle(
                    "Connect automatically when the phone is tethering",
                    isOn: Binding(
                        get: { model.status?.settings.autoConnect ?? true },
                        set: { model.setAutoConnect($0) })
                )
                .disabled(model.status == nil)
                Picker(
                    "Use the phone for internet",
                    selection: Binding(get: { model.routing }, set: { model.choose($0) })
                ) {
                    Text("Automatic").tag(Routing.automatic)
                    Text("Always").tag(Routing.always)
                    Text("Never").tag(Routing.never)
                }
                .disabled(model.status == nil)
                if let status = model.status, status.state == .connected {
                    LabeledContent("Address", value: model.address ?? "None yet")
                    LabeledContent(
                        "Data used",
                        value: "\(Format.bytes(status.counters.rxBytes)) down, "
                            + "\(Format.bytes(status.counters.txBytes)) up")
                }
            }
            Section("Menu bar") {
                Toggle("Show download speed", isOn: $model.showsSpeed)
                Toggle("Notify when the phone connects or disconnects", isOn: $model.notifies)
                if model.notificationsBlocked {
                    LabeledContent("Notifications are blocked by macOS") {
                        Button("Allow…") { model.openNotificationSettings() }
                    }
                }
            }
            Section("Troubleshooting") {
                LabeledContent("Logs") {
                    Button("Link") { NSWorkspace.shared.open(Places.daemonLog) }
                    Button("Helper") { NSWorkspace.shared.open(Places.helperLog) }
                }
                LabeledContent("Diagnostics") {
                    Button("Copy") { Task { await model.copyDiagnostics(reportingIn: \.settingsMessage) } }
                }
                LabeledContent("Version", value: model.status?.version ?? "Not running")
            }
            if let message = model.settingsMessage {
                Text(message).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(width: 440)
        .fixedSize(horizontal: false, vertical: true)
        .onReceive(
            NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)
        ) { _ in
            Task { await model.checkNotifications() }
        }
        .onDisappear { model.settingsMessage = nil }
    }
}
