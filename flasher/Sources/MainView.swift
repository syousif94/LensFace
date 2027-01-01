import SwiftUI

/// The window: the sections on the left with the watch's status under them, the chosen section
/// on the right.
struct MainView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var flasher: FlasherModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        NavigationSplitView {
            List(selection: $manager.section) {
                ForEach(ManagerModel.Section.allCases) { section in
                    Label(section.title, systemImage: section.symbol)
                        .badge(section == .macAccess ? manager.pending.count : 0)
                        .tag(section)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                SidebarStatus(manager: manager, screen: manager.screen)
            }
            .navigationSplitViewColumnWidth(min: 180, ideal: 200, max: 260)
        } detail: {
            Group {
                switch manager.section ?? .watch {
                case .watch: WatchView(manager: manager)
                case .chats: ChatsView(manager: manager, model: manager.chats)
                case .macAccess: MacAccessView(manager: manager)
                case .skills: SkillsView(manager: manager, model: manager.skills)
                case .scripts: ScriptsView(manager: manager, model: manager.scripts)
                case .firmware: FlasherView(model: flasher, manager: manager, wifi: manager.wifiInstall)
                }
            }
            .navigationTitle((manager.section ?? .watch).title)
        }
        .frame(minWidth: 860, minHeight: 560)
        .onAppear { manager.openMainWindow = { openWindow(id: "main") } }
    }
}

/// The paired watch at the foot of the sidebar: its name and how it is. A click goes to the
/// Watch section.
struct SidebarStatus: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var screen: FaceScreenModel

    var body: some View {
        VStack(spacing: 0) {
            Divider()
            Button {
                manager.section = .watch
            } label: {
                HStack(spacing: 8) {
                    StatusDot(status: manager.status)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(manager.paired?.name ?? "No watch paired")
                            .font(.callout.weight(.medium))
                            .lineLimit(1)
                        if manager.paired != nil {
                            Text(manager.status.title)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Show the watch")
            .accessibilityLabel("\(manager.paired?.name ?? "Watch"): \(manager.status.title)")
        }
    }
}

/// Green while the watch answers, orange while it sleeps, grey otherwise.
struct StatusDot: View {
    var status: ManagerModel.WatchStatus

    var body: some View {
        Circle()
            .fill(color)
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }

    private var color: Color {
        switch status {
        case .connected: .green
        case .asleep: .orange
        case .offline, .unpaired: Color(nsColor: .tertiaryLabelColor)
        }
    }
}

/// The dot and the word for it, side by side.
struct StatusLabel: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var screen: FaceScreenModel

    var body: some View {
        HStack(spacing: 6) {
            StatusDot(status: manager.status)
            Text(manager.status.title).foregroundStyle(.secondary)
        }
    }
}

/// Shown in place of a section that needs a paired watch.
struct NeedsWatch: View {
    @ObservedObject var manager: ManagerModel
    var what: String

    var body: some View {
        ContentUnavailableView {
            Label("No watch paired", systemImage: "stopwatch")
        } description: {
            Text("Pair a watch to see its \(what).")
        } actions: {
            Button("Go to Watch") { manager.section = .watch }
        }
    }
}

/// A line of small grey or red text under a list or an editor.
struct StatusLine: View {
    var text: String?
    var isError = true

    var body: some View {
        if let text {
            VStack(spacing: 0) {
                Divider()
                Label(text, systemImage: isError ? "exclamationmark.triangle.fill" : "info.circle")
                    .font(.callout)
                    .foregroundStyle(isError ? .red : .secondary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
            }
            .background(.bar)
        }
    }
}

/// Monospaced text that can be selected, in a box of its own: a command, or what it printed.
struct CodeBox: View {
    var text: String
    var font: Font = .system(.body, design: .monospaced)
    var lineLimit: Int?

    var body: some View {
        Text(text)
            .font(font)
            .lineLimit(lineLimit)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(.quaternary.opacity(0.6), in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
    }
}

/// A plain text editor for code and instructions, filling the space it is given.
struct CodeEditor: View {
    @Binding var text: String
    var failed = false

    var body: some View {
        TextEditor(text: $text)
            .font(.system(.body, design: .monospaced))
            .autocorrectionDisabled()
            .scrollContentBackground(.hidden)
            .padding(.horizontal, 11)
            .padding(.vertical, 12)
            .background(Color(nsColor: .textBackgroundColor))
            .overlay(alignment: .top) { Rectangle().fill(failed ? AnyShapeStyle(.red) : AnyShapeStyle(.separator)).frame(height: 1) }
    }
}

/// The name and description above an editor, as two labelled fields, with room for a note under them.
struct EditorFields<Note: View>: View {
    @Binding var name: String
    @Binding var description: String
    var namePrompt: String
    var descriptionPrompt: String
    var disabled = false
    @ViewBuilder var note: Note

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow {
                    Text("Name").foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                    TextField("Name", text: $name, prompt: Text(namePrompt))
                        .frame(maxWidth: 280)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                GridRow {
                    Text("Description").foregroundStyle(.secondary)
                    TextField("Description", text: $description, prompt: Text(descriptionPrompt))
                }
            }
            .textFieldStyle(.roundedBorder)
            .labelsHidden()
            .disabled(disabled)
            note
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }
}
