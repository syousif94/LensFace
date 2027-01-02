import Foundation
import Network

// The iPhone's side of pairing with LensFlash on a Mac: finding the Mac, and the calls to it.

/// A Mac running LensFlash, from its Bonjour advertisement (`_lensflash._tcp`).
struct DiscoveredMac: Identifiable, Equatable {
    /// A name LensFlash made up for itself once, the same every time.
    var id: String
    var name: String
    /// Its Bonjour host name and the port LensFlash listens on, as "Sammys-Mac.local:47821".
    /// The name stays good when the Mac's address on the network changes.
    var address: String

    /// nil when the advertisement lacks the id, the host or the port.
    init?(name: String, txt: [String: String]) {
        guard let id = txt["id"], !id.isEmpty, let host = txt["host"], !host.isEmpty, let port = txt["port"].flatMap(Int.init) else { return nil }
        self.id = id
        self.name = txt["name"] ?? name
        address = "\(host):\(port)"
    }
}

/// The Bonjour service LensFlash on the Mac announces, for the iPhone app.
enum MacAdvertisement {
    static let type = "_lensflash._tcp"

    /// What the advertisement says: who the Mac is, and the name and port to call it at.
    static func txt(id: String, name: String, host: String, port: UInt16) -> [String: String] {
        ["id": id, "name": name, "host": host, "port": String(port)]
    }
}

/// Watches for Macs running LensFlash on the local network.
final class MacBrowser: @unchecked Sendable {
    private var browser: NWBrowser?
    /// Called on the main queue with every Mac in sight.
    var onChange: (@Sendable ([DiscoveredMac]) -> Void)?

    func start() {
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: MacAdvertisement.type, domain: nil), using: .tcp)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            var macs: [DiscoveredMac] = []
            for result in results {
                guard case .service(let name, _, _, _) = result.endpoint, case .bonjour(let txt) = result.metadata,
                      let mac = DiscoveredMac(name: name, txt: txt.dictionary), !macs.contains(where: { $0.id == mac.id }) else { continue }
                macs.append(mac)
            }
            self?.onChange?(macs.sorted { $0.name < $1.name })
        }
        browser.stateUpdateHandler = { [weak self] state in
            if case .failed = state {
                self?.browser?.cancel()
                DispatchQueue.main.asyncAfter(deadline: .now() + 5) { self?.start() }
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }
}

/// Something the Mac refused, or that kept the iPhone from reaching it, in words for the user.
struct MacFailure: LocalizedError, Equatable {
    var message: String
    /// The HTTP status, when the Mac answered at all.
    var status: Int?
    var errorDescription: String? { message }
}

/// The calls an iPhone makes to LensFlash on the Mac (`PhoneAccess` answers them).
enum MacClient {
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 6
        configuration.waitsForConnectivity = false
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: configuration)
    }()

    private static func call(_ address: String, token: String? = nil, path: String, post body: [String: Any]? = nil) async throws -> [String: Any] {
        guard let url = WatchClient.url(address: address, path: path) else { throw MacFailure(message: "“\(address)” is not an address.") }
        var request = URLRequest(url: url)
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let data: Data, response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch {
            throw MacFailure(message: "Could not reach the Mac: \(error.localizedDescription)")
        }
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        let answer = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        guard (200..<300).contains(status) else {
            throw MacFailure(message: answer["error"] as? String ?? "The Mac answered with error \(status).", status: status)
        }
        return answer
    }

    /// Asks the Mac to pair. It answers with the code it shows, and its name.
    static func askToPair(_ address: String, phoneID: String, name: String, token: String) async throws -> (code: String, mac: String) {
        let answer = try await call(address, path: "/v1/phone/pair", post: ["id": phoneID, "name": name, "token": token])
        return (answer["code"] as? String ?? "", answer["mac"] as? String ?? "Mac")
    }

    /// "waiting", "paired", "declined" or "none".
    static func pairingState(_ address: String, token: String) async throws -> String {
        try await call(address, token: token, path: "/v1/phone/pair")["state"] as? String ?? "none"
    }

    /// The watch the Mac is paired with, if it is paired with one. The failure's status is 401
    /// once the Mac has forgotten this iPhone.
    static func face(_ address: String, token: String) async throws -> (mac: String, face: SharedFace?) {
        let answer = try await call(address, token: token, path: "/v1/phone/face")
        return (answer["mac"] as? String ?? "Mac", (answer["face"] as? [String: Any]).flatMap(SharedFace.init))
    }

    static func unpair(_ address: String, token: String) async throws {
        _ = try await call(address, token: token, path: "/v1/phone/unpair", post: [:])
    }
}
