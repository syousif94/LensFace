import Foundation
import Security

/// The pairing with a watch as the Mac hands it to the user's iPhone: enough to find the watch
/// on the network and to be let in by it. The Mac made the token when it paired; the watch
/// knows no other, so the iPhone uses the Mac's.
struct SharedFace: Codable, Equatable {
    /// Twelve hex characters that stay the same for one watch; its Bonjour advertisement carries them.
    var id: String
    var name: String
    /// Where the Mac last saw it. The iPhone looks for it by `id` and only falls back to this.
    var address: String
    var token: String
    /// The Mac it is paired with.
    var mac: String
    /// When the Mac paired with it, in seconds since 1970. A later pairing replaces an earlier one.
    var at: Double

    var dictionary: [String: Any] {
        ["id": id, "name": name, "address": address, "token": token, "mac": mac, "at": at]
    }

    init(id: String, name: String, address: String, token: String, mac: String, at: Double) {
        (self.id, self.name, self.address, self.token, self.mac, self.at) = (id, name, address, token, mac, at)
    }

    /// nil unless the id and a token of the right kind are there.
    init?(_ values: [String: Any]) {
        guard let id = values["id"] as? String, !id.isEmpty, let token = values["token"] as? String, Pairing.isToken(token) else { return nil }
        self.init(id: id, name: values["name"] as? String ?? "LensFace", address: values["address"] as? String ?? "", token: token,
                  mac: values["mac"] as? String ?? "Mac", at: (values["at"] as? NSNumber)?.doubleValue ?? 0)
    }
}

/// The pairing in the user's iCloud key-value store, which LensFlash on the Mac writes and
/// LensFace on the iPhone reads. Both apps name the same store in their entitlements; an app
/// signed without that entitlement reads and writes a store of its own that goes nowhere.
enum CloudPairing {
    static let key = "face"

    private static var store: NSUbiquitousKeyValueStore { .default }

    /// Whether this build was signed to use the store. Always so on the iPhone, where every
    /// build has a provisioning profile; on the Mac only a build signed with one.
    static let available: Bool = {
        #if os(macOS)
        guard let task = SecTaskCreateFromSelf(nil) else { return false }
        return SecTaskCopyValueForEntitlement(task, "com.apple.developer.ubiquity-kvstore-identifier" as CFString, nil) != nil
        #else
        return true
        #endif
    }()

    static func publish(_ face: SharedFace?) {
        if let face {
            guard read() != face else { return }
            store.set(face.dictionary, forKey: key)
        } else {
            guard store.object(forKey: key) != nil else { return }
            store.removeObject(forKey: key)
        }
        store.synchronize()
    }

    static func read() -> SharedFace? {
        store.dictionary(forKey: key).flatMap(SharedFace.init)
    }

    /// Calls `changed` on the main queue whenever iCloud brings another value, and asks iCloud
    /// for what it has now.
    static func observe(_ changed: @escaping @Sendable () -> Void) {
        NotificationCenter.default.addObserver(forName: NSUbiquitousKeyValueStore.didChangeExternallyNotification, object: store, queue: .main) { _ in changed() }
        store.synchronize()
    }
}
