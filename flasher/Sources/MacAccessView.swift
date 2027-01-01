import SwiftUI

/// The Mac Access section: the commands that wait for an answer, then everything that was asked.
struct MacAccessView: View {
    @ObservedObject var manager: ManagerModel

    var body: some View {
        List {
            if !manager.macAccessEnabled {
                Label("Mac access is switched off. The watch's requests are refused.", systemImage: "hand.raised.fill")
                    .foregroundStyle(.secondary)
            }
            if !manager.pending.isEmpty {
                Section("Waiting for you") {
                    ForEach(manager.pending) { record in
                        PendingRequest(manager: manager, record: record)
                    }
                }
            }
            Section("Commands") {
                let answered = manager.records.filter { $0.state != .pending }
                if answered.isEmpty {
                    Text("Nothing has been asked yet.").foregroundStyle(.secondary)
                }
                ForEach(answered) { record in
                    LoggedCommand(record: record)
                }
            }
        }
        .listStyle(.inset)
    }
}

/// One command that waits: what it is, why, who asked, and the two answers.
struct PendingRequest: View {
    @ObservedObject var manager: ManagerModel
    var record: CommandRecord
    var compact = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(record.command)
                .font(.system(compact ? .caption : .body, design: .monospaced))
                .lineLimit(compact ? 4 : nil)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
            if !record.reason.isEmpty {
                Text(record.reason).font(compact ? .caption : .callout)
            }
            HStack {
                Text("\(record.write ? "Can change things" : "Read-only") · from \(PendingRequest.source(record)) · \(record.date.formatted(date: .omitted, time: .shortened))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Deny") { manager.deny(record.id) }
                Button("Approve") { manager.approve(record.id) }
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(compact ? .small : .regular)
        }
        .padding(.vertical, 4)
    }

    static func source(_ record: CommandRecord) -> String {
        record.source == "chat" || record.source.isEmpty ? "a chat" : "the script “\(record.source)”"
    }
}

/// One line of the log; its output opens underneath.
struct LoggedCommand: View {
    var record: CommandRecord
    @State private var open = false

    var body: some View {
        DisclosureGroup(isExpanded: $open) {
            VStack(alignment: .leading, spacing: 6) {
                if !record.reason.isEmpty {
                    Text(record.reason).font(.callout)
                }
                Text(record.command)
                    .font(.callout.monospaced())
                    .textSelection(.enabled)
                if let output = record.output, !output.isEmpty {
                    ScrollView {
                        Text(output)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 220)
                    .padding(8)
                    .background(.quaternary, in: RoundedRectangle(cornerRadius: 6))
                } else if record.state == .done {
                    Text("No output.").font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 4)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: record.write ? "pencil" : "eye")
                    .foregroundStyle(.secondary)
                    .help(record.write ? "Could change things; you approved or denied it" : "Read-only; ran in the sandbox")
                Text(record.command)
                    .font(.callout.monospaced())
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer()
                Text(Self.outcome(record))
                    .font(.caption)
                    .foregroundStyle(Self.failed(record) ? .red : .secondary)
                Text(record.date.formatted(date: .abbreviated, time: .shortened))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    static func outcome(_ record: CommandRecord) -> String {
        switch record.state {
        case .pending: "Waiting"
        case .running: "Running…"
        case .denied: "Denied"
        case .expired: "Not answered"
        case .done: record.exit == 0 ? "Done" : "Exit \(record.exit ?? -1)"
        }
    }

    static func failed(_ record: CommandRecord) -> Bool {
        record.state == .denied || (record.state == .done && record.exit != 0)
    }
}
