import Foundation
import SwiftUI

/// The chats of one watch: the copy on this device, brought up to date whenever the watch answers.
@MainActor
final class ChatsModel: ObservableObject {
    @Published private(set) var chats: [StoredChat] = []
    /// The ids the watch still holds, once it has been asked.
    @Published private(set) var onWatch: Set<String>?
    @Published private(set) var status: String?
    @Published private(set) var syncing = false
    /// A question typed here is on its way to the watch, or the watch is still answering it.
    @Published private(set) var asking = false
    /// Why the last typed question was not taken.
    @Published var askError: String?

    private unowned let manager: any WatchLink

    init(manager: any WatchLink) {
        self.manager = manager
    }

    /// Sends a typed question to the watch, which answers aloud. Then reads the chats every
    /// two seconds until the turn has arrived, for up to a minute. Answers the id of the chat
    /// the question landed in, or nil when the watch refused it or the turn never showed.
    func ask(_ text: String) async -> String? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !asking, let connection = manager.connection else { return nil }
        asking = true
        defer { asking = false }
        askError = nil
        let before = Dictionary(uniqueKeysWithValues: chats.map { ($0.id, $0.turns.count) })
        do {
            try await manager.client.ask(connection.address, token: connection.token, text: text)
        } catch let failure as WatchFailure where failure.status == 409 {
            askError = "The watch is in the middle of a chat. Try again when it has finished."
            return nil
        } catch let failure as WatchFailure where failure.status == 404 {
            askError = "This watch's firmware cannot take typed questions yet. Update it first."
            return nil
        } catch {
            askError = error.localizedDescription
            return nil
        }
        for _ in 0..<30 {
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            if Task.isCancelled { return nil }
            await sync()
            if let grown = chats.first(where: { $0.turns.count > before[$0.id, default: 0] }) { return grown.id }
        }
        return nil
    }

    private var archive: ChatArchive? { manager.archiveWatchID.map { ChatArchive(watchID: $0) } }

    /// Fetches the chats that are new or have grown, then shows what is on disk.
    func sync() async {
        guard !syncing else { return }
        chats = archive?.all() ?? []
        guard let connection = manager.connection, let archive else {
            status = chats.isEmpty ? nil : "These chats were saved from a watch that is no longer paired."
            onWatch = nil
            return
        }
        syncing = true
        defer { syncing = false }
        do {
            let list = try await manager.client.chats(connection.address, token: connection.token)
            for summary in list where archive.needsFetch(summary) {
                let turns = try await manager.client.chat(connection.address, token: connection.token, id: summary.id)
                try archive.save(StoredChat(summary: summary, turns: turns))
            }
            onWatch = Set(list.map(\.id))
            status = nil
        } catch {
            onWatch = nil
            status = "Showing the chats saved on \(Device.here). \(error.localizedDescription)"
        }
        chats = archive.all()
    }

    /// Removes a chat from the watch and from this device. A chat the watch still holds is only
    /// removed here once the watch has removed it, or it would come back with the next sync.
    func remove(_ id: String) async {
        if let connection = manager.connection, onWatch?.contains(id) != false {
            do {
                try await manager.client.removeChat(connection.address, token: connection.token, id: id)
            } catch let failure as WatchFailure where failure.status == 404 {
            } catch {
                if onWatch == nil, manager.reachable == false {
                    status = "The watch must be reachable to delete a chat. \(error.localizedDescription)"
                } else {
                    status = error.localizedDescription
                }
                return
            }
        }
        archive?.remove(id)
        onWatch?.remove(id)
        chats = archive?.all() ?? []
    }
}

/// The skills on the watch, and the one being edited.
@MainActor
final class SkillsModel: ObservableObject {
    @Published private(set) var skills: [SkillSummary] = []
    @Published var draft: Skill?
    /// The name the draft was loaded under; nil for a new skill.
    @Published private(set) var editing: String?
    @Published private(set) var status: String?
    @Published private(set) var busy = false

    private unowned let manager: any WatchLink

    init(manager: any WatchLink) {
        self.manager = manager
    }

    func refresh() async {
        guard let connection = manager.connection else { return }
        do {
            skills = try await manager.client.skills(connection.address, token: connection.token)
            status = nil
        } catch {
            status = error.localizedDescription
        }
    }

    func open(_ name: String?) async {
        guard let name, let connection = manager.connection else { return }
        guard name != editing else { return }
        do {
            draft = try await manager.client.skill(connection.address, token: connection.token, name: name)
            editing = name
            status = nil
        } catch {
            status = error.localizedDescription
        }
    }

    func startNew() {
        draft = Skill(name: "", description: "", instructions: "")
        editing = nil
        status = nil
    }

    var canSave: Bool {
        guard let draft, !busy else { return false }
        return !draft.builtin && Skill.isValid(name: draft.name)
    }

    func save() async {
        guard let draft, let connection = manager.connection, canSave else { return }
        busy = true
        defer { busy = false }
        do {
            try await manager.client.save(draft, on: connection.address, token: connection.token)
            // Saved under another name: the watch has a new skill, and the old one goes.
            if let old = editing, old != draft.name {
                try? await manager.client.removeSkill(connection.address, token: connection.token, name: old)
            }
            editing = draft.name
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }

    func delete() async {
        guard let connection = manager.connection, let name = editing else {
            draft = nil
            return
        }
        do {
            try await manager.client.removeSkill(connection.address, token: connection.token, name: name)
            draft = nil
            editing = nil
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }
}

/// The scripts on the watch, the one being edited, and what the running one is doing.
@MainActor
final class ScriptsModel: ObservableObject {
    @Published private(set) var list = ScriptList()
    @Published var draft: Script?
    @Published private(set) var editing: String?
    @Published private(set) var status: String?
    /// What the watch said when it could not compile the draft; it names the line.
    @Published private(set) var compileError: String?
    @Published private(set) var busy = false
    /// The scripts' icons, by name.
    @Published private(set) var icons: [String: PlatformImage] = [:]
    /// The size the watch gave for each icon held, to notice a new one.
    private var iconSizes: [String: Int] = [:]

    private unowned let manager: any WatchLink

    init(manager: any WatchLink) {
        self.manager = manager
    }

    func refresh() async {
        guard let connection = manager.connection else { return }
        do {
            let list = try await manager.client.scripts(connection.address, token: connection.token)
            if list != self.list { self.list = list }
            status = nil
            await fetchIcons(connection)
        } catch {
            status = error.localizedDescription
        }
    }

    /// Fetches the icons that are new or were drawn again, and drops those of scripts that are gone.
    private func fetchIcons(_ connection: WatchConnection) async {
        let wanted = Dictionary(list.scripts.filter { $0.icon > 0 }.map { ($0.name, $0.icon) }, uniquingKeysWith: { first, _ in first })
        for name in iconSizes.keys where wanted[name] == nil {
            iconSizes[name] = nil
            icons[name] = nil
        }
        for (name, size) in wanted where iconSizes[name] != size {
            guard let data = try? await manager.client.scriptIcon(connection.address, token: connection.token, name: name),
                  let image = PlatformImage(data: data) else { continue }
            iconSizes[name] = size
            icons[name] = image
        }
    }

    /// Whether the script being edited waits for its icon.
    var drawingIcon: Bool {
        editing.map { list.icons.drawing.contains($0) } ?? false
    }

    /// Asks the watch for a new icon for the script being edited, of `idea` when that is not empty.
    func drawIcon(of idea: String) async {
        guard let connection = manager.connection, let name = editing else { return }
        do {
            try await manager.client.drawScriptIcon(connection.address, token: connection.token, name: name, idea: idea.trimmingCharacters(in: .whitespacesAndNewlines))
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }

    func open(_ name: String?) async {
        guard let name, let connection = manager.connection, name != editing else { return }
        do {
            draft = try await manager.client.script(connection.address, token: connection.token, name: name)
            editing = name
            compileError = nil
            status = nil
        } catch {
            status = error.localizedDescription
        }
    }

    func startNew() {
        draft = Script(name: "", description: "", code: "")
        editing = nil
        compileError = nil
        status = nil
    }

    var canSave: Bool {
        guard let draft, !busy else { return false }
        return !draft.name.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// Saves the draft; false when the watch refused it.
    @discardableResult
    func save() async -> Bool {
        guard let draft, let connection = manager.connection, canSave else { return false }
        busy = true
        defer { busy = false }
        do {
            try await manager.client.save(draft, on: connection.address, token: connection.token)
            if let old = editing, old != draft.name {
                try? await manager.client.removeScript(connection.address, token: connection.token, name: old)
            }
            editing = draft.name
            compileError = nil
            await refresh()
            return true
        } catch let failure as WatchFailure where failure.status == 400 {
            compileError = failure.message
        } catch {
            status = error.localizedDescription
        }
        return false
    }

    /// Saves the draft as it stands, then runs it.
    func run() async {
        guard await save(), let name = editing, let connection = manager.connection else { return }
        do {
            try await manager.client.runScript(connection.address, token: connection.token, name: name)
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }

    /// Runs a stored script as it is on the watch.
    func run(named name: String) async {
        guard let connection = manager.connection else { return }
        do {
            try await manager.client.runScript(connection.address, token: connection.token, name: name)
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }

    func stop() async {
        guard let connection = manager.connection else { return }
        do {
            try await manager.client.stopScript(connection.address, token: connection.token)
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }

    func delete() async {
        guard let connection = manager.connection, let name = editing else {
            draft = nil
            return
        }
        do {
            try await manager.client.removeScript(connection.address, token: connection.token, name: name)
            draft = nil
            editing = nil
            await refresh()
        } catch {
            status = error.localizedDescription
        }
    }
}
