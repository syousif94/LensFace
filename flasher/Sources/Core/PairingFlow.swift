import Foundation
import SystemConfiguration

/// The steps of pairing, from asking the watch to the press of its button.
enum PairingFlow {
    /// Asks the watch at `address` to pair with `token`, shows the code, and waits up to
    /// `patience` seconds for the button. Throws a `WatchFailure` saying what went wrong.
    static func pair(client: WatchClient = .shared, address: String, macName: String, port: UInt16, token: String,
                     patience: Int = 60, showCode: @Sendable (String) async -> Void) async throws {
        guard let host = Pairing.localAddress(toward: address) else {
            throw WatchFailure(message: "This Mac has no network address the watch could reach.")
        }
        let code = Pairing.code(forToken: token)
        let shown = try await client.askToPair(address, name: macName, host: host, port: port, token: token)
        // Both ends derive the code from the token; a different one means the watch heard something else.
        guard shown == code else { throw WatchFailure(message: "The watch answered with a different code. Try again.") }
        await showCode(code)
        for _ in 0..<patience {
            try await Task.sleep(nanoseconds: 1_000_000_000)
            switch try await client.pairingState(address, token: token) {
            case "paired": return
            case "declined": throw WatchFailure(message: "Pairing was declined on the watch.")
            case "none": throw WatchFailure(message: "The watch stopped waiting. Try again.")
            default: continue
            }
        }
        throw WatchFailure(message: "Nobody pressed the watch's button in time.")
    }

    static var macName: String { Host.current().localizedName ?? "Mac" }

    /// This Mac's name on the local network, such as "Sammys-Mac.local", which other devices
    /// can call it by wherever its address moves.
    static var bonjourHost: String {
        if let name = SCDynamicStoreCopyLocalHostName(nil) as String?, !name.isEmpty { return name + ".local" }
        return ProcessInfo.processInfo.hostName
    }
}
