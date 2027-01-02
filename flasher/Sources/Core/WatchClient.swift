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
    /// For sending firmware, which takes far longer than any other call.
    private let uploads: URLSession
    private var last: Task<Void, Never>?

    init() {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 5
        configuration.timeoutIntervalForResource = 15
        configuration.httpMaximumConnectionsPerHost = 1
        configuration.waitsForConnectivity = false
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        session = URLSession(configuration: configuration)
        let patient = URLSessionConfiguration.ephemeral
        patient.timeoutIntervalForRequest = 180
        patient.timeoutIntervalForResource = 600
        patient.httpMaximumConnectionsPerHost = 1
        patient.waitsForConnectivity = false
        uploads = URLSession(configuration: patient)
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
        let session = session
        return try await inTurn { [request] in
            let data: Data, response: URLResponse
            do {
                (data, response) = try await session.data(for: request)
            } catch {
                throw WatchFailure(message: "Could not reach the watch: \(error.localizedDescription)")
            }
            return try Self.checked(data, response)
        }
    }

    /// Runs one exchange with the watch once every earlier one has finished.
    private func inTurn(_ exchange: @escaping @Sendable () async throws -> Data) async throws -> Data {
        let previous = last
        let turn = Task { () throws -> Data in
            await previous?.value
            return try await exchange()
        }
        last = Task { _ = try? await turn.value }
        return try await turn.value
    }

    /// The answer's body, or the failure the watch described.
    private static func checked(_ data: Data, _ response: URLResponse) throws -> Data {
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        let answer = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        guard (200..<300).contains(status), answer?["ok"] as? Bool != false else {
            throw WatchFailure(message: answer?["error"] as? String ?? "The watch answered with error \(status).", status: status)
        }
        return data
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

    // MARK: - The screen, the log, and questions typed on the Mac

    /// The picture on the watch's screen, still packed; `ScreenFrame.decode` unpacks it. The
    /// failure's status is 409 while the screen is off, and 404 on firmware that cannot do this.
    func screen(_ address: String, token: String) async throws -> Data {
        try await call(address, token: token, path: "/api/screen")
    }

    /// The watch's recent log lines.
    func log(_ address: String, token: String) async throws -> String {
        String(decoding: try await call(address, token: token, path: "/api/log"), as: UTF8.self)
    }

    /// Asks the watch a question as if it had been spoken. The watch answers aloud, and the
    /// turn appears in its chats. The failure's status is 409 while it is busy with a chat.
    func ask(_ address: String, token: String, text: String) async throws {
        _ = try await call(address, token: token, path: "/api/ask", post: ["text": text])
    }

    // MARK: - Its buttons and its touch screen, worked from afar

    enum Button: String {
        /// A press of the left button, a press of the right one, and the left one held.
        case left, right, hold
    }

    /// Presses one of the watch's buttons. A watch that sleeps only wakes. The failure's status
    /// is 404 on firmware that cannot do this.
    func press(_ address: String, token: String, button: Button) async throws {
        _ = try await call(address, token: token, path: "/api/input", post: ["button": button.rawValue])
    }

    /// One finger's touch, played on the watch as it was made: points on its 466 by 466 screen,
    /// each with the milliseconds since the finger came down. The watch takes 64 points at most.
    func touch(_ address: String, token: String, path: [(x: Int, y: Int, ms: Int)]) async throws {
        _ = try await call(address, token: token, path: "/api/input", post: ["touch": path.map { [$0.x, $0.y, $0.ms] }])
    }

    /// Puts the watch to sleep, or wakes it. Any device on the network may ask this.
    func sleep(_ address: String, _ asleep: Bool) async throws {
        _ = try await call(address, path: "/api/action", post: ["sleep": asleep])
    }

    // MARK: - Its settings

    /// Changes settings of the face, by the names its setup page uses: `brightness` and `volume`
    /// from 0 to 1, `cBg` as `#rrggbb`. With `saved` false the watch shows them without writing
    /// them down, for a slider that is still moving; the next saved change keeps them too.
    /// Any device on the network may ask this.
    func configure(_ address: String, _ settings: [String: Any], saved: Bool = true) async throws {
        _ = try await call(address, path: "/api/config", query: saved ? [] : [("try", "1")], post: settings)
    }

    /// Calls the watch something else; its hotspot and its `.local` address follow. A blank name
    /// is the one it came with. Answers with the name and the address it has now. The failure's
    /// status is 404 on firmware that cannot do this.
    func rename(_ address: String, to name: String) async throws -> (name: String, host: String) {
        let reply: WatchReply = try decoded(try await call(address, path: "/api/name", post: ["name": name]))
        return (reply.name ?? name, reply.host ?? "")
    }

    // MARK: - Firmware over Wi-Fi

    /// Sends an app image to the watch, which writes it to its spare partition, checks it, and
    /// restarts into it about a second after answering. `progress` hears how much of the image
    /// has been sent, from 0 to 1, on some background queue. Takes up to a minute or so; other
    /// calls wait meanwhile. The failure's status is 400 when the watch refuses (its message
    /// says why, such as being busy), and 404 on firmware that cannot do this.
    func installFirmware(_ address: String, token: String, image: Data, progress: @escaping @Sendable (Double) -> Void) async throws {
        if let problem = FirmwareImage.problem(forWiFi: image) { throw WatchFailure(message: problem) }
        guard let url = Self.url(address: address, path: "/api/firmware") else {
            throw WatchFailure(message: "“\(address)” is not an address.")
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        // The watch is silent while it checks the image, so this waits far longer than other calls.
        request.timeoutInterval = 180
        let session = uploads
        _ = try await inTurn { [request] in
            let data: Data, response: URLResponse
            do {
                (data, response) = try await session.upload(for: request, from: image, delegate: UploadProgress(report: progress))
            } catch {
                throw WatchFailure(message: "The image did not reach the watch: \(error.localizedDescription)")
            }
            return try Self.checked(data, response)
        }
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

    /// The script's icon as the watch keeps it: a small PNG.
    func scriptIcon(_ address: String, token: String, name: String) async throws -> Data {
        try await call(address, token: token, path: "/api/script/icon", query: [("name", name)])
    }

    /// Asks the watch to draw the script a new icon, of `idea` when that says what to show.
    /// The watch draws it once it is free, which takes a minute or so.
    func drawScriptIcon(_ address: String, token: String, name: String, idea: String) async throws {
        _ = try await call(address, token: token, path: "/api/script/icon", post: ["name": name, "text": idea])
    }
}

/// Passes on how much of an upload has been sent.
private final class UploadProgress: NSObject, URLSessionTaskDelegate {
    let report: @Sendable (Double) -> Void

    init(report: @escaping @Sendable (Double) -> Void) {
        self.report = report
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64, totalBytesSent: Int64, totalBytesExpectedToSend: Int64) {
        guard totalBytesExpectedToSend > 0 else { return }
        report(min(1, Double(totalBytesSent) / Double(totalBytesExpectedToSend)))
    }
}

/// What can be told about a firmware file before it is sent anywhere.
enum FirmwareImage {
    /// Larger than any app partition the watch has.
    static let largestApp = 16 << 20

    /// Why `image` cannot be installed over Wi-Fi, or nil when it looks like an app image.
    /// The watch checks it again, properly; this only catches the wrong file early.
    static func problem(forWiFi image: Data) -> String? {
        guard image.count >= 1024, image.first == 0xE9 else { return "This file is not a LensFace firmware image." }
        // The whole-flash image begins with the bootloader and has the partition table at 0x8000.
        let table = image.startIndex + 0x8000
        if image.count > 0x8002, image[table] == 0xAA, image[table + 1] == 0x50 {
            return "This is the whole-flash image, for flashing over USB. Over Wi-Fi the watch takes the app image, lensface-fw.bin."
        }
        guard image.count <= largestApp else { return "This file is too large to be a LensFace app image." }
        return nil
    }
}
