import Foundation

/// What the Mac answers to the watch: which requests are let in, which commands run at once,
/// and which wait for the user. It knows nothing of sockets or windows, so it can be checked
/// on its own.
final class MacService: @unchecked Sendable {
    struct Settings {
        /// The paired watch's token; nil while no watch is paired, when every request is refused.
        var token: String?
        var enabled = true
        var askBeforeReads = false
        /// Extra folders the read-only sandbox hides.
        var unreadable: [String] = []
    }

    static let longestWait: TimeInterval = 25

    let requests = RunRequests()
    /// The iPhones paired with this Mac, which have their own addresses and their own tokens.
    let phones = PhoneAccess()
    var readOnlyTimeLimit = CommandRunner.readOnlyTimeLimit
    var approvedTimeLimit = CommandRunner.approvedTimeLimit
    /// Called with each request that now waits for the user, on a background thread.
    var onPending: (@Sendable (CommandRecord) -> Void)?

    private let lock = NSLock()
    private var stored = Settings()

    var settings: Settings {
        get { lock.lock(); defer { lock.unlock() }; return stored }
        set { lock.lock(); stored = newValue; lock.unlock() }
    }

    func handle(_ request: HTTPRequest) async -> HTTPResponse {
        if request.path.hasPrefix("/v1/phone/") { return phones.handle(request) }
        let settings = settings
        guard let token = settings.token, let given = request.bearerToken, Pairing.sameToken(given, token) else {
            return .failure(401, "This watch is not paired with LensFlash")
        }
        guard request.path == "/v1/run" else { return .failure(404, "No such address") }
        requests.expire()
        switch request.method {
        case "POST": return await run(request, settings)
        case "GET": return await status(request)
        default: return .failure(405, "Only GET and POST are answered")
        }
    }

    private func run(_ request: HTTPRequest, _ settings: Settings) async -> HTTPResponse {
        guard settings.enabled else { return .failure(403, "Mac access is switched off in LensFlash") }
        guard let body = (try? JSONSerialization.jsonObject(with: request.body)) as? [String: Any],
              let command = body["command"] as? String, !command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return .failure(400, "The request needs a command")
        }
        // Anything not plainly marked read-only is treated as a write.
        let write = body["write"] as? Bool ?? true
        let reason = body["reason"] as? String ?? ""
        let source = body["source"] as? String ?? "chat"
        if write || settings.askBeforeReads {
            let record = requests.ask(command: command, reason: reason, source: source, write: write)
            onPending?(record)
            return HTTPResponse(json: ["status": "pending", "id": record.id])
        }
        let result = await execute(command, sandboxed: true, settings)
        requests.log(command: command, reason: reason, source: source, exit: result.exit, output: result.output)
        return HTTPResponse(json: ["status": "done", "exit": Int(result.exit), "output": result.output])
    }

    private func status(_ request: HTTPRequest) async -> HTTPResponse {
        guard let id = request.query["id"], requests.record(id) != nil else { return .failure(404, "No such request") }
        let wait = min(max(Double(request.query["wait"] ?? "") ?? 0, 0), Self.longestWait)
        guard let record = await requests.wait(for: id, seconds: wait) else { return .failure(404, "No such request") }
        var answer: [String: Any] = ["status": record.status, "id": record.id]
        if record.state == .done {
            answer["exit"] = Int(record.exit ?? 0)
            answer["output"] = record.output ?? ""
        }
        return HTTPResponse(json: answer)
    }

    /// The user said yes: the command runs, and the watch finds the result when it next asks.
    /// A request that was only asked about because reads are asked about too stays in the sandbox.
    func approve(_ id: String) {
        guard let record = requests.approve(id) else { return }
        let settings = settings
        Task.detached {
            let result = await self.execute(record.command, sandboxed: !record.write, settings)
            self.requests.finish(id, exit: result.exit, output: result.output)
        }
    }

    func deny(_ id: String) {
        requests.deny(id)
    }

    private func execute(_ command: String, sandboxed: Bool, _ settings: Settings) async -> CommandRunner.Result {
        let profile = sandboxed ? CommandRunner.readOnlyProfile(unreadable: settings.unreadable) : nil
        let limit = sandboxed ? readOnlyTimeLimit : approvedTimeLimit
        return await withCheckedContinuation { done in
            DispatchQueue.global(qos: .userInitiated).async {
                done.resume(returning: CommandRunner.run(command, profile: profile, timeLimit: limit))
            }
        }
    }
}
