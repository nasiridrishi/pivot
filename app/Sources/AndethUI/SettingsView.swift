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
                    "Compare connections and recommend the steadiest",
                    isOn: Binding(
                        get: { model.status?.settings.watchLinks ?? false },
                        set: { model.setWatchLinks($0) })
                )
                .disabled(model.status == nil)
                LabeledContent {
                    // The border tells it from a setting that only shows a value.
                    TextField(
                        "Your own server", text: $model.hostDraft,
                        prompt: Text("vpn.example.com")
                    )
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 170)
                    .onSubmit { model.saveHost() }
                    .onAppear { model.showHost() }
                } label: {
                    Text("Your own server (optional)")
                    Text("A server you rely on, like a work VPN. It counts most when Pivot compares connections. Press Return to save.")
                }
                .disabled(model.status?.settings.watchLinks != true)
                Toggle(
                    "Open at login",
                    isOn: Binding(
                        get: { model.opensAtLogin }, set: { model.setOpensAtLogin($0) }))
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
