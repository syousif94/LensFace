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

    /// Whether the pairing is put in iCloud for the iPhone app.
    static let shareOverICloudKey = "shareOverICloud"
    /// When the Mac paired with its watch, in seconds since 1970.
    static let pairedAtKey = "pairedAt"
    /// The name this Mac announces itself under to the iPhone app; made up once.
    static let macIDKey = "macID"

    static let defaults: UserDefaults = {
        let defaults = UserDefaults.standard
        defaults.register(defaults: [keepInMenuBarKey: true, macAccessEnabledKey: true, askBeforeReadsKey: false, shareOverICloudKey: true])
        return defaults
    }()

    static var keepInMenuBar: Bool { defaults.bool(forKey: keepInMenuBarKey) }
}
