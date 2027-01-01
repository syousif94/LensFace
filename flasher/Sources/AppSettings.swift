import Foundation

/// The settings kept in UserDefaults, and their names there.
enum AppSettings {
    static let keepInMenuBarKey = "keepInMenuBar"
    static let macAccessEnabledKey = "macAccessEnabled"
    static let askBeforeReadsKey = "askBeforeReads"
    static let unreadableFoldersKey = "unreadableFolders"
    static let pairedWatchIDKey = "pairedWatchID"
    static let pairedWatchNameKey = "pairedWatchName"
    /// Kept after unpairing, so the saved chats can still be read.
    static let lastWatchIDKey = "lastWatchID"
    /// The last address each watch was seen at, by watch id.
    static let watchAddressesKey = "watchAddresses"

    static let defaults: UserDefaults = {
        let defaults = UserDefaults.standard
        defaults.register(defaults: [keepInMenuBarKey: true, macAccessEnabledKey: true, askBeforeReadsKey: false])
        return defaults
    }()

    static var keepInMenuBar: Bool { defaults.bool(forKey: keepInMenuBarKey) }
}
