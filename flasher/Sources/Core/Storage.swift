import Foundation
import Security

/// Where the app keeps its files: Application Support/LensFlash.
enum AppFiles {
    static var root: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("LensFlash", isDirectory: true)
    }

    /// A name that is safe as one path component, whatever the watch sent.
    static func fileName(_ text: String) -> String {
        let kept = text.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") }
        return kept.isEmpty ? "unnamed" : String(kept.prefix(64))
    }
}

/// A chat as it is kept on disk: the watch's summary and every turn.
struct StoredChat: Codable, Equatable, Identifiable {
    var summary: ChatSummary
    var turns: [ChatTurn]
    var id: String { summary.id }
}

/// The copy of one watch's chats on this Mac, so they can be read while the watch is off and
/// after the watch has dropped old ones.
struct ChatArchive {
    let folder: URL

    init(root: URL = AppFiles.root, watchID: String) {
        folder = root.appendingPathComponent("chats", isDirectory: true).appendingPathComponent(AppFiles.fileName(watchID), isDirectory: true)
    }

    private func file(_ id: String) -> URL {
        folder.appendingPathComponent(AppFiles.fileName(id) + ".json")
    }

    /// Newest first.
    func all() -> [StoredChat] {
        let files = (try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "json" }
            .compactMap { try? JSONDecoder().decode(StoredChat.self, from: Data(contentsOf: $0)) }
            .sorted { ($0.summary.at, $0.id) > ($1.summary.at, $1.id) }
    }

    func chat(_ id: String) -> StoredChat? {
        try? JSONDecoder().decode(StoredChat.self, from: Data(contentsOf: file(id)))
    }

    /// Whether the watch's copy has grown or changed since this one was saved.
    func needsFetch(_ summary: ChatSummary) -> Bool {
        guard let kept = chat(summary.id) else { return true }
        return kept.summary.bytes != summary.bytes || kept.summary.turns != summary.turns
    }

    func save(_ chat: StoredChat) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try JSONEncoder().encode(chat).write(to: file(chat.id), options: .atomic)
    }

    func remove(_ id: String) {
        try? FileManager.default.removeItem(at: file(id))
    }
}

/// The log of commands, kept between launches.
enum CommandLogFile {
    static var url: URL { AppFiles.root.appendingPathComponent("commands.json") }

    static func load(from url: URL = url) -> [CommandRecord] {
        (try? JSONDecoder().decode([CommandRecord].self, from: Data(contentsOf: url))) ?? []
    }

    static func save(_ records: [CommandRecord], to url: URL = url) {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? JSONEncoder().encode(Array(records.suffix(RunRequests.kept))).write(to: url, options: .atomic)
    }
}

/// The paired watch's token, kept in the Keychain under the watch's id.
enum TokenStore {
    private static func query(_ watchID: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: Pairing.keychainService, kSecAttrAccount as String: watchID]
    }

    @discardableResult
    static func save(_ token: String, for watchID: String) -> Bool {
        SecItemDelete(query(watchID) as CFDictionary)
        var item = query(watchID)
        item[kSecValueData as String] = Data(token.utf8)
        item[kSecAttrLabel as String] = "LensFlash pairing"
        return SecItemAdd(item as CFDictionary, nil) == errSecSuccess
    }

    static func token(for watchID: String) -> String? {
        var item = query(watchID)
        item[kSecReturnData as String] = true
        item[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        guard SecItemCopyMatching(item as CFDictionary, &found) == errSecSuccess, let data = found as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func remove(for watchID: String) {
        SecItemDelete(query(watchID) as CFDictionary)
    }
}
