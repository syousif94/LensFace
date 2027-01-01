import SwiftUI

/// The Mac Access section: the commands that wait for an answer, then what was asked before,
/// then the switches.
struct MacAccessView: View {
    @ObservedObject var manager: ManagerModel
    @State private var showingAll = false

    /// As many answered commands as are shown before "Show All".
    private static let recent = 8

    var body: some View {
        Form {
            if !manager.macAccessEnabled {
                Section {
                    Label("Mac access is switched off. The watch's requests are refused.", systemImage: "hand.raised.fill")
                        .foregroundStyle(.secondary)
                }
            }
            if !manager.pending.isEmpty {
                Section("Waiting for you") {
                    ForEach(manager.pending) { record in
                        PendingRequest(manager: manager, record: record)
                    }
                }
            }
            let answered = manager.records.filter { $0.state != .pending }
            Section {
                if answered.isEmpty {
                    Text("Nothing has been asked yet.").foregroundStyle(.secondary)
                }
                ForEach(showingAll ? answered : Array(answered.prefix(Self.recent))) { record in
                    LoggedCommand(record: record)
                }
                if answered.count > Self.recent {
                    Button(showingAll ? "Show Fewer" : "Show All \(answered.count)") { showingAll.toggle() }
                        .buttonStyle(.link)
                }
            } header: {
                Text("History")
            }
            MacAccessSettings(manager: manager)
        }
        .formStyle(.grouped)
    }
}

/// One command that waits: why, what it is, who asked, and the two answers.
struct PendingRequest: View {
    @ObservedObject var manager: ManagerModel
    var record: CommandRecord
    var compact = false

    var body: some View {
        VStack(alignment: .leading, spacing: compact ? 6 : 10) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: record.write ? "pencil.circle.fill" : "eye.circle.fill")
                    .foregroundStyle(record.write ? .orange : .blue)
                Text(record.write ? "Wants to run a command" : "Wants to read on this Mac")
                    .font(compact ? .callout.weight(.semibold) : .headline)
                Spacer()
                Text(record.date.formatted(date: .omitted, time: .shortened))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !record.reason.isEmpty {
                Text(record.reason)
                    .font(compact ? .callout : .body)
                    .lineLimit(compact ? 3 : nil)
                    .fixedSize(horizontal: false, vertical: true)
            }
            CodeBox(text: record.command, font: .system(compact ? .caption : .body, design: .monospaced), lineLimit: compact ? 4 : nil)
            HStack {
                Text("From \(PendingRequest.source(record)) · \(record.write ? "can change things" : "read-only")")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Deny") { manager.deny(record.id) }
                Button("Approve") { manager.approve(record.id) }
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(compact ? .small : .regular)
        }
        .padding(.vertical, compact ? 2 : 6)
    }

    static func source(_ record: CommandRecord) -> String {
        record.source == "chat" || record.source.isEmpty ? "a chat" : "the script “\(record.source)”"
    }
}

/// One line of the history; the reason, the whole command and its output open underneath.
struct LoggedCommand: View {
    var record: CommandRecord
    @State private var open = false

    var body: some View {
        DisclosureGroup(isExpanded: $open) {
            VStack(alignment: .leading, spacing: 8) {
                if !record.reason.isEmpty {
                    Text(record.reason).font(.callout)
                }
                CodeBox(text: record.command, font: .system(.callout, design: .monospaced))
                if let output = record.output, !output.isEmpty {
                    ScrollView {
                        Text(output)
                            .font(.system(.caption, design: .monospaced))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 8)
                    }
                    .frame(maxHeight: 220)
                    .background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 6))
                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
                } else if record.state == .done {
                    Text("No output.").font(.caption).foregroundStyle(.secondary)
                }
                Text("\(Self.outcome(record)) · from \(PendingRequest.source(record)) · \(record.write ? "could change things" : "read-only, in the sandbox") · \(record.date.formatted(date: .abbreviated, time: .standard))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .padding(.vertical, 6)
        } label: {
            HStack(spacing: 8) {
                Self.icon(record)
                    .frame(width: 18)
                    .help(Self.outcome(record))
                Text(record.command)
                    .font(.system(.callout, design: .monospaced))
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 12)
                if Self.failed(record) || record.state == .expired || record.state == .running {
                    Text(Self.outcome(record))
                        .font(.caption)
                        .foregroundStyle(Self.failed(record) ? .red : .secondary)
                }
                Text(Self.when(record.date))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
            .contentShape(Rectangle())
            .onTapGesture { withAnimation { open.toggle() } }
        }
    }

    @ViewBuilder static func icon(_ record: CommandRecord) -> some View {
        switch record.state {
        case .pending: Image(systemName: "clock").foregroundStyle(.secondary)
        case .running: ProgressView().controlSize(.small)
        case .denied: Image(systemName: "xmark.circle.fill").foregroundStyle(.red)
        case .expired: Image(systemName: "clock.badge.xmark").foregroundStyle(.secondary)
        case .done:
            if record.exit == 0 {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
            } else {
                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.red)
            }
        }
    }

    /// The time for today's commands, the date and time for older ones.
    static func when(_ date: Date) -> String {
        date.formatted(date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated, time: .shortened)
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
