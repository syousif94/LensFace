import SwiftUI

@main
struct FlasherApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var flasher = FlasherModel()
    /// Not observed here: the scenes do not depend on what the manager publishes, and a scene
    /// that is rebuilt on every change writes `isInserted` back, which would be another change.
    private let manager = ManagerModel.shared
    @AppStorage(AppSettings.keepInMenuBarKey, store: AppSettings.defaults) private var keepInMenuBar = true

    var body: some Scene {
        Window("LensFlash", id: "main") {
            MainView(manager: manager, flasher: flasher)
                .onAppear {
                    NSApp.setActivationPolicy(.regular)
                    manager.start()
                    flasher.start()
                    #if DEBUG
                    DebugSnapshots.startIfAsked(manager: manager)
                    #endif
                }
        }
        .defaultSize(width: 980, height: 660)
        .commands { CommandGroup(replacing: .newItem) {} }

        MenuBarExtra(isInserted: Binding(get: { keepInMenuBar }, set: { if $0 != keepInMenuBar { keepInMenuBar = $0 } })) {
            MenuBarView(manager: manager)
        } label: {
            MenuBarLabel(manager: manager)
        }
        .menuBarExtraStyle(.window)
    }
}

/// Decides what closing the window means. With "Keep running in the menu bar" on, the app
/// stays, without a Dock icon, so the watch can still reach this Mac; with it off, closing the
/// window quits as it always did.
final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        !AppSettings.keepInMenuBar
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { note in
            guard AppSettings.keepInMenuBar, let closing = note.object as? NSWindow, Self.isOrdinary(closing) else { return }
            // Once the window is really gone: no other window left means no Dock icon.
            DispatchQueue.main.async {
                let open = NSApp.windows.contains { $0 !== closing && $0.isVisible && Self.isOrdinary($0) }
                if !open { NSApp.setActivationPolicy(.accessory) }
            }
        }
    }

    /// A window of the app's own, as opposed to the menu bar's panel or a file dialog.
    private static func isOrdinary(_ window: NSWindow) -> Bool {
        window.styleMask.contains(.titled) && !(window is NSPanel)
    }
}
