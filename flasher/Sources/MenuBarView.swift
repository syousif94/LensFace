import SwiftUI

/// The icon in the menu bar. It is filled while a command waits for an answer.
struct MenuBarLabel: View {
    @ObservedObject var manager: ManagerModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Image(systemName: manager.pending.isEmpty ? "stopwatch" : "stopwatch.fill")
            .accessibilityLabel("LensFlash")
            // The label is there as long as the menu bar item is, so it can always open the window.
            .onAppear { manager.openMainWindow = { openWindow(id: "main") } }
    }
}

/// What the menu bar item shows: the watch and how it is, and the commands that wait.
struct MenuBarView: View {
    @ObservedObject var manager: ManagerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                if manager.paired != nil {
                    // Live only while this panel is open.
                    FacePreview(screen: manager.screen, diameter: 96)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(manager.paired?.name ?? "No watch paired")
                        .font(.headline)
                        .lineLimit(1)
                    if manager.paired != nil {
                        StatusLabel(manager: manager, screen: manager.screen).font(.callout)
                    } else {
                        Text("Open LensFlash to pair one.").font(.callout).foregroundStyle(.secondary)
                    }
                    if manager.paired != nil, !manager.macAccessEnabled {
                        Label("Mac access is off", systemImage: "hand.raised.fill")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .padding(.top, 2)
                    }
                }
                Spacer(minLength: 0)
            }

            if !manager.pending.isEmpty {
                Divider()
                ForEach(manager.pending.prefix(3)) { record in
                    PendingRequest(manager: manager, record: record, compact: true)
                }
                if manager.pending.count > 3 {
                    Text("and \(manager.pending.count - 3) more").font(.caption).foregroundStyle(.secondary)
                }
            }

            Divider()
            HStack {
                Button("Open LensFlash") { manager.showMainWindow(manager.pending.isEmpty ? nil : .macAccess) }
                Spacer()
                Button("Quit") { NSApp.terminate(nil) }
            }
        }
        .padding(16)
        .frame(width: 320)
    }
}
