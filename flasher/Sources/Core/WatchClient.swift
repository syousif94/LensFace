import Foundation

/// Something the watch refused, or that kept the app from reaching it, in words for the user.
struct WatchFailure: LocalizedError, Equatable {
    var message: String
    /// The HTTP status, when the watch answered at all.
    var status: Int?
    var errorDescription: String? { message }
}

/// Talks to the watch's web API. The watch answers one request at a time, so every call waits
/// for the one before it; an actor alone would let them overlap while one awaits its answer.
actor WatchClient {
    static let shared = WatchClient()

    private let session: URLSession
    private var last: Task<Void, Never>?

    init() {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 5
        configuration.timeoutIntervalForResource = 15
        configuration.httpMaximumConnectionsPerHost = 1
        configuration.waitsForConnectivity = false
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        session = URLSession(configuration: configuration)
    }

    /// `http://<address><path>?<query>`, the query values percent-encoded. The address may carry a port.
    static func url(address: String, path: String, query: [(String, String)] = []) -> URL? {
        let (host, port) = Pairing.split(address: address)
        guard !host.isEmpty, !host.contains("/"), !host.contains(" ") else { return nil }
        let plain = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        let pairs = query.map { "\($0.0)=\($0.1.addingPercentEncoding(withAllowedCharacters: plain) ?? "")" }
        return URL(string: "http://\(host)\(port.map { ":\($0)" } ?? "")\(path)\(pairs.isEmpty ? "" : "?" + pairs.joined(separator: "&"))")
    }

    /// One call, after every earlier one has finished. A body makes it a POST.
    func call(_ address: String, token: String? = nil, path: String, query: [(String, String)] = [], post body: [String: Any]? = nil) async throws -> Data {
        guard let url = Self.url(address: address, path: path, query: query) else {
            throw WatchFailure(message: "“\(address)” is not an address.")
        }
        var request = URLRequest(url: url)
        if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
        if let body {
            request.httpMethod = "POST"
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let previous = last
        let session = session
        let turn = Task { () throws -> Data in
            await previous?.value
            let data: Data, response: URLResponse
            do {
                (data, response) = try await session.data(for: request)
            } catch {
                throw WatchFailure(message: "Could not reach the watch: \(error.localizedDescription)")
            }
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            let answer = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
            guard (200..<300).contains(status), answer?["ok"] as? Bool != false else {
                throw WatchFailure(message: answer?["error"] as? String ?? "The watch answered with error \(status).", status: status)
            }
            return data
        }
        last = Task { _ = try? await turn.value }
        return try await turn.value
    }

    private func decoded<T: Decodable>(_ data: Data) throws -> T {
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw WatchFailure(message: "The watch sent an answer the app cannot read.")
        }
    }

    // MARK: - The watch itself

    func state(_ address: String) async throws -> WatchState {
        try decoded(try await call(address, path: "/api/state"))
    }

    /// Asks the watch to pair. It answers with the code it shows, which must be the code this end derives.
    func askToPair(_ address: String, name: String, host: String, port: UInt16, token: String) async throws -> String {
        let body: [String: Any] = ["name": name, "host": host, "port": Int(port), "token": token]
        let reply: WatchReply = try decoded(try await call(address, path: "/api/pair", post: body))
        return reply.code ?? ""
    }

    /// "waiting", "paired", "declined" or "none".
    func pairingState(_ address: String, token: String) async throws -> String {
        let reply: WatchReply = try decoded(try await call(address, token: token, path: "/api/pair"))
        return reply.state ?? "none"
    }

    /// Tells the watch where the Mac listens now.
    func hello(_ address: String, token: String, name: String, host: String, port: UInt16) async throws {
        _ = try await call(address, token: token, path: "/api/mac/hello", post: ["name": name, "host": host, "port": Int(port)])
    }

    func unpair(_ address: String, token: String) async throws {
        _ = try await call(address, token: token, path: "/api/unpair", post: [:])
    }

    // MARK: - Chats

    func chats(_ address: String, token: String) async throws -> [ChatSummary] {
        let reply: WatchReply = try decoded(try await call(address, token: token, path: "/api/chats"))
        return reply.chats ?? []
    }

    func chat(_ address: String, token: String, id: String) async throws -> [ChatTurn] {
        let reply: WatchReply = try decoded(try await call(address, token: token, path: "/api/chat", query: [("id", id)]))
        return reply.turns ?? []
    }

    func removeChat(_ address: String, token: String, id: String) async throws {
        _ = try await call(address, token: token, path: "/api/chat/remove", post: ["id": id])
    }

    // MARK: - Skills

    func skills(_ address: String, token: String) async throws -> [SkillSummary] {
        let reply: WatchReply = try decoded(try await call(address, token: token, path: "/api/skills"))
        return reply.skills ?? []
    }

    func skill(_ address: String, token: String, name: String) async throws -> Skill {
        try decoded(try await call(address, token: token, path: "/api/skill", query: [("name", name)]))
    }

    func save(_ skill: Skill, on address: String, token: String) async throws {
        _ = try await call(address, token: token, path: "/api/skill", post: ["name": skill.name, "description": skill.description, "instructions": skill.instructions])
    }

    func removeSkill(_ address: String, token: String, name: String) async throws {
        _ = try await call(address, token: token, path: "/api/skill/remove", post: ["name": name])
    }

    // MARK: - Scripts

    func scripts(_ address: String, token: String) async throws -> ScriptList {
        try decoded(try await call(address, token: token, path: "/api/scripts"))
    }

    func script(_ address: String, token: String, name: String) async throws -> Script {
        try decoded(try await call(address, token: token, path: "/api/script", query: [("name", name)]))
    }

    /// The watch compiles the script as it saves it; a mistake comes back as the failure's message.
    func save(_ script: Script, on address: String, token: String) async throws {
        _ = try await call(address, token: token, path: "/api/script", post: ["name": script.name, "description": script.description, "code": script.code])
    }

    func runScript(_ address: String, token: String, name: String) async throws {
        _ = try await call(address, token: token, path: "/api/script/run", post: ["name": name])
    }

    func stopScript(_ address: String, token: String) async throws {
        _ = try await call(address, token: token, path: "/api/script/stop", post: [:])
    }

    func removeScript(_ address: String, token: String, name: String) async throws {
        _ = try await call(address, token: token, path: "/api/script/remove", post: ["name": name])
    }
}
