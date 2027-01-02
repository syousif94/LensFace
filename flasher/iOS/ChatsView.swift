import SwiftUI

/// The watch's chats, as they are kept on this iPhone: still here while the watch is away.
struct ChatsView: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var chats: ChatsModel

    var body: some View {
        NavigationStack {
            List {
                ForEach(chats.chats) { chat in
                    NavigationLink(value: chat.id) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(chat.summary.title.isEmpty ? "Chat" : chat.summary.title)
                                .lineLimit(2)
                            Text("\(chat.summary.date.formatted(date: .abbreviated, time: .shortened)) · \(chat.turns.count) \(chat.turns.count == 1 ? "turn" : "turns")")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .swipeActions {
                        Button("Delete", role: .destructive) { Task { await chats.remove(chat.id) } }
                    }
                }
                if let status = chats.status {
                    Section { StatusFooter(text: status, isError: false) }
                }
            }
            .overlay {
                if chats.chats.isEmpty {
                    ContentUnavailableView("No chats yet", systemImage: "bubble.left.and.bubble.right",
                                           description: Text(chats.syncing ? "Reading the watch's chats…" : "Chats with the watch appear here."))
                }
            }
            .navigationTitle("Chats")
            .navigationDestination(for: String.self) { id in ChatView(chats: chats, id: id) }
            .refreshable { await chats.sync() }
            .task { await chats.sync() }
        }
    }
}

/// One chat: what was asked on the right, what the watch did and answered on the left.
struct ChatView: View {
    @ObservedObject var chats: ChatsModel
    var id: String

    var body: some View {
        let chat = chats.chats.first { $0.id == id }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array((chat?.turns ?? []).enumerated()), id: \.offset) { _, turn in
                    Text(turn.q)
                        .padding(.horizontal, 13)
                        .padding(.vertical, 9)
                        .foregroundStyle(.white)
                        .background(.tint, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        .padding(.leading, 44)
                    ForEach(Array(turn.tools.enumerated()), id: \.offset) { _, tool in
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: "wrench.and.screwdriver")
                            Text(verbatim: tool).lineLimit(2)
                        }
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    }
                    Text(turn.a)
                        .padding(.horizontal, 13)
                        .padding(.vertical, 9)
                        .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.trailing, 44)
                }
            }
            .textSelection(.enabled)
            .padding(16)
        }
        .navigationTitle(chat?.summary.date.formatted(date: .abbreviated, time: .shortened) ?? "Chat")
        .navigationBarTitleDisplayMode(.inline)
    }
}
