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

/// What the menu bar item shows: how things stand, what waits, and the last few commands.
struct MenuBarView: View {
    @ObservedObject var manager: ManagerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Circle()
                    .fill(manager.paired == nil ? Color.secondary : manager.reachable ? .green : .orange)
                    .frame(width: 8, height: 8)
                Text(manager.summary).font(.headline)
            }
            if manager.paired != nil, !manager.macAccessEnabled {
                Text("Mac access is switched off.").font(.caption).foregroundStyle(.secondary)
            }

            if !manager.pending.isEmpty {
                Divider()
                Text("Waiting for you").font(.caption).foregroundStyle(.secondary)
                ForEach(manager.pending.prefix(3)) { record in
                    PendingRequest(manager: manager, record: record, compact: true)
                }
                if manager.pending.count > 3 {
                    Text("and \(manager.pending.count - 3) more").font(.caption).foregroundStyle(.secondary)
                }
            }

            let recent = manager.records.filter { $0.state != .pending }.prefix(4)
            if !recent.isEmpty {
                Divider()
                Text("Recent commands").font(.caption).foregroundStyle(.secondary)
                ForEach(Array(recent)) { record in
                    HStack(spacing: 6) {
                        Text(record.command).font(.caption.monospaced()).lineLimit(1).truncationMode(.tail)
                        Spacer()
                        Text(LoggedCommand.outcome(record))
                            .font(.caption)
                            .foregroundStyle(LoggedCommand.failed(record) ? .red : .secondary)
                    }
                }
            }

            Divider()
            HStack {
                Button("Open LensFlash") { manager.showMainWindow(manager.pending.isEmpty ? nil : .macAccess) }
                Spacer()
                Button("Quit") { NSApp.terminate(nil) }
            }
        }
        .padding(12)
        .frame(width: 340)
    }
}
