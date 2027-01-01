import SwiftUI

/// The Chats section: the chats on the left, the chosen one's transcript on the right.
struct ChatsView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var model: ChatsModel
    @State private var selection: String?
    @State private var confirmingDelete = false

    var body: some View {
        if manager.archiveWatchID == nil {
            NeedsWatch(manager: manager, what: "chats")
        } else {
            VStack(spacing: 0) {
                HSplitView {
                    List(model.chats, selection: $selection) { chat in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(chat.summary.title.isEmpty ? "Untitled chat" : chat.summary.title).lineLimit(2)
                            Text(chat.summary.date.formatted(date: .abbreviated, time: .shortened)
                                + (model.onWatch?.contains(chat.id) == false ? " · only on this Mac" : ""))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 2)
                    }
                    .frame(minWidth: 200, idealWidth: 240, maxWidth: 340)

                    Group {
                        if let chat = model.chats.first(where: { $0.id == selection }) {
                            Transcript(chat: chat)
                        } else {
                            ContentUnavailableView(model.chats.isEmpty ? "No chats yet" : "Choose a chat", systemImage: "bubble.left.and.bubble.right",
                                                   description: Text(model.chats.isEmpty ? "What you ask the watch appears here." : ""))
                        }
                    }
                    .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
                }
                StatusLine(text: model.status, isError: false)
            }
            .toolbar {
                ToolbarItemGroup {
                    if model.syncing { ProgressView().controlSize(.small) }
                    Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.sync() } }
                        .disabled(model.syncing)
                    Button("Delete", systemImage: "trash") { confirmingDelete = true }
                        .disabled(selection == nil)
                }
            }
            // Brought up to date when the section appears, and every 30 seconds while it shows.
            .task {
                while !Task.isCancelled {
                    await model.sync()
                    try? await Task.sleep(nanoseconds: 30_000_000_000)
                }
            }
            .confirmationDialog("Delete this chat?", isPresented: $confirmingDelete) {
                Button("Delete", role: .destructive) {
                    guard let id = selection else { return }
                    selection = nil
                    Task { await model.remove(id) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("It is removed from the watch and from this Mac.")
            }
        }
    }
}

/// One chat: what was said on the right, what the agent answered on the left, and in small
/// grey lines between them what the agent did on the way.
struct Transcript: View {
    var chat: StoredChat

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array(chat.turns.enumerated()), id: \.offset) { _, turn in
                    if !turn.q.isEmpty {
                        bubble(turn.q, mine: true)
                    }
                    ForEach(Array(turn.tools.enumerated()), id: \.offset) { _, tool in
                        Text(tool)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .padding(.leading, 6)
                    }
                    if !turn.a.isEmpty {
                        bubble(turn.a, mine: false)
                    }
                    if turn.t > 0 {
                        Text(Date(timeIntervalSince1970: TimeInterval(turn.t)).formatted(date: .omitted, time: .shortened))
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                            .padding(.leading, 6)
                    }
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func bubble(_ text: String, mine: Bool) -> some View {
        Text(text)
            .textSelection(.enabled)
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .foregroundStyle(mine ? Color.white : Color.primary)
            .background(mine ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.quaternary), in: RoundedRectangle(cornerRadius: 14))
            .frame(maxWidth: 460, alignment: mine ? .trailing : .leading)
            .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
    }
}
