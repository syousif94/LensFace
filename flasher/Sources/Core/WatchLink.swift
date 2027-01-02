import Foundation

/// What a call to the paired watch needs.
struct WatchConnection: Equatable {
    var id: String
    var address: String
    var token: String
}

/// What the models of a watch's chats, skills, scripts and screen need from the app around
/// them, on the Mac and on the iPhone alike: the way to the watch, and somewhere to say
/// whether it answered.
@MainActor
protocol WatchLink: AnyObject {
    var client: WatchClient { get }
    /// nil while no watch is paired, or its token is not known.
    var connection: WatchConnection? { get }
    /// Whether a watch is paired at all.
    var hasWatch: Bool { get }
    /// The watch whose saved chats are shown.
    var archiveWatchID: String? { get }
    /// Whether the watch answered the last time it was called.
    var reachable: Bool { get }
    /// The watch answered a call, or failed to.
    func heard(fromWatch answered: Bool)
    /// The watch answered that it does not know this token.
    func refused()
}

/// The device the app runs on, in words for a sentence.
enum Device {
    #if os(macOS)
    static let here = "this Mac"
    #else
    static let here = "this iPhone"
    #endif
}
