import SwiftUI

/// The Chats section: the chats on the left, the chosen one's conversation on the right, and
/// under it a field for asking the watch something from the keyboard.
struct ChatsView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var model: ChatsModel
    @State private var selection: String?
    @State private var confirmingDelete = false
    @State private var question = ""
    @FocusState private var typing: Bool

    var body: some View {
        if manager.archiveWatchID == nil {
            NeedsWatch(manager: manager, what: "chats")
        } else {
            VStack(spacing: 0) {
                HSplitView {
                    List(model.chats, selection: $selection) { chat in
                        VStack(alignment: .leading, spacing: 3) {
                            Text(chat.summary.title.isEmpty ? "Untitled chat" : chat.summary.title)
                                .lineLimit(2)
                            Text(Self.when(chat.summary.date)
                                + (model.onWatch?.contains(chat.id) == false ? " · only on this Mac" : ""))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 3)
                    }
                    .frame(minWidth: 200, idealWidth: 240, maxWidth: 280)

                    VStack(spacing: 0) {
                        Group {
                            if let chat = model.chats.first(where: { $0.id == selection }) {
                                Transcript(chat: chat, waiting: model.asking)
                            } else {
                                ContentUnavailableView(model.chats.isEmpty ? "No chats yet" : "Choose a chat", systemImage: "bubble.left.and.bubble.right",
                                                       description: Text(model.chats.isEmpty ? "What you ask the watch appears here." : "Or ask the watch something below."))
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        composer
                    }
                    .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color(nsColor: .textBackgroundColor))
                }
                StatusLine(text: model.status, isError: false)
            }
            .toolbar {
                ToolbarItemGroup {
                    if model.syncing { ProgressView().controlSize(.small) }
                    Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.sync() } }
                        .disabled(model.syncing)
                        .help("Read the chats from the watch")
                    Button("Delete", systemImage: "trash") { confirmingDelete = true }
                        .disabled(selection == nil)
                        .help("Delete this chat")
                }
            }
            // Brought up to date when the section appears, and every 30 seconds while it shows.
            .task {
                while !Task.isCancelled {
                    await model.sync()
                    if selection == nil { selection = model.chats.first?.id }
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

    /// The field at the foot of the conversation. The watch answers a typed question aloud,
    /// as it would a spoken one.
    private var composer: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let problem = model.askError {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .font(.callout)
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
            }
            HStack(spacing: 8) {
                TextField("Ask", text: $question, prompt: Text(manager.connection == nil ? "Pair the watch to ask it something" : "Ask the watch…"), axis: .vertical)
                    .lineLimit(1...4)
                    .textFieldStyle(.plain)
                    .focused($typing)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 16))
                    .overlay(RoundedRectangle(cornerRadius: 16).strokeBorder(.separator))
                    .onSubmit(send)
                if model.asking {
                    ProgressView().controlSize(.small).frame(width: 24, height: 24)
                } else {
                    Button(action: send) {
                        Image(systemName: "arrow.up.circle.fill").font(.system(size: 24))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(canSend ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.tertiary))
                    .disabled(!canSend)
                    .help("Send to the watch")
                    .accessibilityLabel("Send")
                }
            }
            .disabled(manager.connection == nil)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }

    private var canSend: Bool {
        manager.connection != nil && !model.asking && !question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func send() {
        guard canSend else { return }
        let text = question
        question = ""
        Task {
            if let landed = await model.ask(text) {
                selection = landed
            } else if model.askError != nil, question.isEmpty {
                // Refused: the words go back into the field.
                question = text
            }
        }
    }

    /// "Today, 14:05", "Yesterday, 09:12", or the date.
    private static func when(_ date: Date) -> String {
        let time = date.formatted(date: .omitted, time: .shortened)
        if Calendar.current.isDateInToday(date) { return "Today, \(time)" }
        if Calendar.current.isDateInYesterday(date) { return "Yesterday, \(time)" }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
}

/// One chat: what was said on the right, what the face answered on the left, and in small
/// grey lines between them what the agent did on the way.
struct Transcript: View {
    var chat: StoredChat
    /// A typed question is with the watch, which has not answered yet.
    var waiting = false

    var body: some View {
        ScrollViewReader { reader in
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                Text(chat.summary.date.formatted(date: .complete, time: .shortened))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity)
                    .padding(.bottom, 4)
                ForEach(Array(chat.turns.enumerated()), id: \.offset) { _, turn in
                    if !turn.q.isEmpty {
                        bubble(turn.q, mine: true)
                    }
                    ForEach(Array(turn.tools.enumerated()), id: \.offset) { _, tool in
                        Label(tool, systemImage: "wrench.and.screwdriver")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .padding(.leading, 4)
                    }
                    if !turn.a.isEmpty {
                        bubble(turn.a, mine: false)
                    }
                    if turn.t > 0 {
                        Text(Date(timeIntervalSince1970: TimeInterval(turn.t)).formatted(date: .omitted, time: .shortened))
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                            .padding(.leading, 4)
                            .padding(.bottom, 6)
                    }
                }
                if waiting {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text("The watch is answering…").font(.caption).foregroundStyle(.secondary)
                    }
                    .padding(.leading, 4)
                }
                Color.clear.frame(height: 1).id(Self.end)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        // A short chat starts at the top; a long one is shown at its latest turn.
        .onAppear { reader.scrollTo(Self.end, anchor: .bottom) }
        .onChange(of: chat.id) { reader.scrollTo(Self.end, anchor: .bottom) }
        .onChange(of: chat.turns.count) { withAnimation { reader.scrollTo(Self.end, anchor: .bottom) } }
        .onChange(of: waiting) { withAnimation { reader.scrollTo(Self.end, anchor: .bottom) } }
        }
    }

    private static let end = "end"

    private func bubble(_ text: String, mine: Bool) -> some View {
        Text(text)
            .textSelection(.enabled)
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .foregroundStyle(mine ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
            .background(mine ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.quaternary), in: RoundedRectangle(cornerRadius: 16))
            .frame(maxWidth: 460, alignment: mine ? .trailing : .leading)
            .frame(maxWidth: .infinity, alignment: mine ? .trailing : .leading)
            .accessibilityLabel("\(mine ? "You" : "The face"): \(text)")
    }
}
