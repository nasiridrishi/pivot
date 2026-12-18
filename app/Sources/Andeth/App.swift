import AndethUI
import ServiceManagement
import SwiftUI

@main
enum Main {
    static func main() {
        if CommandLine.arguments.dropFirst().first == "--leave" {
            leave()
        } else {
            AndethApp.main()
        }
    }

    /// `tether uninstall` runs this before it deletes the app, so that no login item is left
    /// pointing at nothing.
    private static func leave() {
        if SMAppService.mainApp.status == .enabled {
            do {
                try SMAppService.mainApp.unregister()
            } catch {
                FileHandle.standardError.write(Data("login item: \(error)\n".utf8))
            }
        }
        guard let identifier = Bundle.main.bundleIdentifier else { return }
        UserDefaults.standard.removePersistentDomain(forName: identifier)
        for app in NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
        where app != .current {
            app.terminate()
        }
    }
}

struct AndethApp: App {
    private let model = Model()

    init() {
        let model = model
        Task { await model.poll() }
    }

    var body: some Scene {
        MenuBarExtra {
            Panel(model: model)
        } label: {
            MenuBarLabel(model: model)
        }
        .menuBarExtraStyle(.window)
        Settings {
            SettingsView(model: model)
        }
    }
}
