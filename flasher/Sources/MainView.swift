import SwiftUI

/// The window: the sections on the left, the chosen one on the right.
struct MainView: View {
    @ObservedObject var manager: ManagerModel
    @ObservedObject var flasher: FlasherModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        NavigationSplitView {
            List(ManagerModel.Section.allCases, selection: $manager.section) { section in
                Label(section.title, systemImage: section.symbol)
                    .badge(section == .macAccess ? manager.pending.count : 0)
            }
            .navigationSplitViewColumnWidth(min: 160, ideal: 180, max: 240)
        } detail: {
            Group {
                switch manager.section ?? .watch {
                case .watch: WatchView(manager: manager)
                case .chats: ChatsView(manager: manager, model: manager.chats)
                case .macAccess: MacAccessView(manager: manager)
                case .skills: SkillsView(manager: manager, model: manager.skills)
                case .scripts: ScriptsView(manager: manager, model: manager.scripts)
                case .firmware: FlasherView(model: flasher)
                }
            }
            .navigationTitle((manager.section ?? .watch).title)
        }
        .frame(minWidth: 760, minHeight: 480)
        .onAppear { manager.openMainWindow = { openWindow(id: "main") } }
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
            Text(text)
                .font(.callout)
                .foregroundStyle(isError ? .red : .secondary)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
        }
    }
}
