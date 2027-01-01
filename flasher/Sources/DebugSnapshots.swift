#if DEBUG
import AppKit
import SwiftUI

/// For looking at the app without a person at the screen, in Debug builds only:
///
///     LensFlash -snapshots <folder>
///
/// The app then reads `<folder>/commands` whenever that file appears, carries out its lines in
/// order, deletes it, and writes `<folder>/done`. A line is one of:
///
///     section watch|chats|macAccess|skills|scripts|firmware
///     size <width> <height>          the window's content size, in points
///     appearance light|dark
///     click <x> <y>                  in points from the top left of the window (or its sheet)
///     row <n>                        chooses a row of the section's list, counting from 0
///     editor                         puts the keyboard at the end of the section's text editor
///     type <text>                    into whatever has the keyboard
///     return                         the Return key
///     menubar                        shows the menu bar panel's contents in a window, or closes it
///     install <file>                 sends an app image to the paired watch over Wi-Fi
///     front                          brings the window in front of other apps' windows
///     tables                         writes tables.txt: the rows of every list in the window
///     wait <seconds>
///     shot <name>                    writes <name>.png of the window, and of its sheet or the
///                                    menu bar panel when one is open
///
/// The pictures are drawn by the app's own views, so no screen recording permission is needed;
/// materials that blur what is behind the window come out flat.
@MainActor
enum DebugSnapshots {
    private static var folder: URL?
    private static var standIn: NSWindow?

    /// Whether the app was started with `-snapshots`. A window then counts as in sight whenever
    /// it is open, since nobody may be at the screen and the display may be locked or covered.
    static let asked = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)["snapshots"] != nil
    private static var timer: Timer?

    static func startIfAsked(manager: ManagerModel) {
        guard timer == nil, let path = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)["snapshots"] as? String else { return }
        let folder = URL(fileURLWithPath: path, isDirectory: true)
        self.folder = folder
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var running = false
        timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
            Task { @MainActor in
                let file = folder.appendingPathComponent("commands")
                guard !running, let text = try? String(contentsOf: file, encoding: .utf8) else { return }
                running = true
                try? FileManager.default.removeItem(at: file)
                for line in text.split(separator: "\n") {
                    await run(String(line), manager: manager)
                }
                try? Data().write(to: folder.appendingPathComponent("done"))
                running = false
            }
        }
    }

    private static var main: NSWindow? {
        NSApp.windows.first { $0.styleMask.contains(.titled) && !($0 is NSPanel) && $0.isVisible && $0.sheetParent == nil }
    }

    private static func tables(in view: NSView?) -> [NSTableView] {
        guard let view else { return [] }
        return (view as? NSTableView).map { [$0] } ?? view.subviews.flatMap { tables(in: $0) }
    }

    private static func run(_ line: String, manager: ManagerModel) async {
        let words = line.split(separator: " ", maxSplits: 1).map(String.init)
        guard let verb = words.first else { return }
        let rest = words.count > 1 ? words[1] : ""
        let numbers = rest.split(separator: " ").compactMap { Double($0) }
        switch verb {
        case "section":
            manager.section = ManagerModel.Section(rawValue: rest)
        case "size" where numbers.count == 2:
            main?.setContentSize(NSSize(width: numbers[0], height: numbers[1]))
        case "appearance":
            NSApp.appearance = NSAppearance(named: rest == "dark" ? .darkAqua : .aqua)
        case "click" where numbers.count == 2:
            guard let window = main?.attachedSheet ?? main, let frame = window.contentView?.superview else { return }
            let point = NSPoint(x: numbers[0], y: frame.bounds.height - numbers[1])
            func event(_ kind: NSEvent.EventType) -> NSEvent? {
                NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
            }
            // A list follows the mouse in a loop of its own once it is pressed, so the release
            // has to be waiting in the queue before the press is handed over.
            if let down = event(.leftMouseDown), let up = event(.leftMouseUp) {
                NSApp.postEvent(up, atStart: false)
                window.sendEvent(down)
            }
        case "type":
            let window = main?.attachedSheet ?? main
            (window?.firstResponder as? NSTextView)?.insertText(rest, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "return":
            guard let window = main?.attachedSheet ?? main else { return }
            for kind in [NSEvent.EventType.keyDown, .keyUp] {
                if let event = NSEvent.keyEvent(with: kind, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                                windowNumber: window.windowNumber, context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36) {
                    window.sendEvent(event)
                }
            }
        case "menubar":
            // The real panel only opens for a real click on the menu bar, so its contents are
            // put in a window of their own here. The command again closes it.
            if let stand = standIn {
                stand.close()
                standIn = nil
            } else {
                let stand = NSPanel(contentRect: NSRect(x: 60, y: 120, width: 320, height: 200), styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
                stand.isReleasedWhenClosed = false
                stand.contentView = NSHostingView(rootView: MenuBarView(manager: manager))
                stand.orderFrontRegardless()
                standIn = stand
            }
        case "install":
            manager.wifiInstall.install(file: URL(fileURLWithPath: rest))
        case "front":
            // In front of other apps' windows without taking the keyboard: a covered window
            // stops reading the watch's screen, as it should.
            main?.orderFrontRegardless()
        case "row" where numbers.count == 1:
            // Lists take no notice of a made-up click, so the row is chosen directly.
            // The section's list is the one furthest right; the sidebar is a list too.
            guard let list = tables(in: main?.contentView?.superview).max(by: { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX }) else { return }
            list.selectRowIndexes([Int(numbers[0])], byExtendingSelection: false)
        case "editor":
            // Puts the keyboard in the window's largest text view: the code or the instructions.
            func texts(in view: NSView?) -> [NSTextView] {
                guard let view else { return [] }
                return (view as? NSTextView).map { [$0] } ?? view.subviews.flatMap { texts(in: $0) }
            }
            if let editor = texts(in: main?.contentView).max(by: { $0.frame.height < $1.frame.height }) {
                main?.makeFirstResponder(editor)
                editor.setSelectedRange(NSRange(location: editor.string.utf16.count, length: 0))
            }
        case "tables":
            // How many rows each list in the window holds, for lists a picture does not show.
            let rows = tables(in: main?.contentView?.superview).map { "\($0.className) \($0.numberOfRows) rows, \(Int($0.frame.width)) wide, selected \($0.selectedRow)" }
            let seen = main.map { "window visible \($0.isVisible), in sight \($0.occlusionState.contains(.visible)), screen \($0.screen?.localizedName ?? "none")" } ?? "no window"
            let windows = NSApp.windows.map { "\($0.className) visible \($0.isVisible) \(Int($0.frame.width))x\(Int($0.frame.height)) views \($0.contentView?.subviews.map { $0.className } ?? [])" }
            try? ([seen] + rows + windows).joined(separator: "\n").write(to: folder!.appendingPathComponent("tables.txt"), atomically: true, encoding: .utf8)
        case "wait":
            try? await Task.sleep(nanoseconds: UInt64((numbers.first ?? 1) * 1_000_000_000))
            return
        case "shot":
            save(main, as: rest)
            save(main?.attachedSheet, as: rest + "-sheet")
            save(standIn, as: rest + "-panel")
            return
        default:
            print("snapshots: cannot \(line)")
        }
        try? await Task.sleep(nanoseconds: 400_000_000)
    }

    private static func save(_ window: NSWindow?, as name: String) {
        guard let folder, let window, let view = window.contentView?.superview ?? window.contentView,
              let picture = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
        view.cacheDisplay(in: view.bounds, to: picture)
        try? picture.representation(using: .png, properties: [:])?.write(to: folder.appendingPathComponent(name + ".png"))
    }
}
#endif
