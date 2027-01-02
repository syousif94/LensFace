import Foundation

/// One command the watch asked for, and what became of it. The same record is the pending
/// request, the answer the watch polls for, and the line in the log.
struct CommandRecord: Codable, Identifiable, Equatable {
    enum State: String, Codable {
        /// Waiting for the user to approve or deny.
        case pending
        /// Approved and still running.
        case running
        case done, denied, expired
    }

    var id: String
    var date: Date
    var command: String
    /// Why the agent wants it, in its own words.
    var reason: String
    /// "chat", or the name of the script that asked.
    var source: String
    var write: Bool
    var state: State
    var exit: Int32?
    var output: String?

    /// The watch is only told "pending" until there is a result: a running command has none yet.
    var status: String {
        switch state {
        case .pending, .running: "pending"
        case .done, .denied, .expired: state.rawValue
        }
    }

    var isSettled: Bool { state == .done || state == .denied || state == .expired }
}

/// The commands asked for so far, newest last, and the only place their state changes.
/// Used from the server's connections and from the window at once, so it locks.
final class RunRequests: @unchecked Sendable {
    /// How long a request waits for the user before it lapses.
    static let answerTime: TimeInterval = 5 * 60
    static let kept = 500

    private let lock = NSLock()
    private var records: [CommandRecord] = []
    private var waiters: [UUID: (id: String, wake: CheckedContinuation<Void, Never>)] = [:]
    /// Called after every change, on whichever thread made it.
    var onChange: (@Sendable () -> Void)?

    /// Oldest first.
    func all() -> [CommandRecord] {
        lock.lock()
        defer { lock.unlock() }
        return records
    }

    func record(_ id: String) -> CommandRecord? {
        lock.lock()
        defer { lock.unlock() }
        return records.first { $0.id == id }
    }

    /// Puts back a saved log. Whatever was still waiting when the app quit was never answered.
    func restore(_ saved: [CommandRecord]) {
        change { records in
            records = saved.suffix(Self.kept).map { record in
                var record = record
                if !record.isSettled { record.state = .expired }
                return record
            }
            return []
        }
    }

    /// A request that waits for the user.
    @discardableResult
    func ask(command: String, reason: String, source: String, write: Bool, now: Date = Date()) -> CommandRecord {
        add(CommandRecord(id: UUID().uuidString, date: now, command: command, reason: reason, source: source, write: write, state: .pending))
    }

    /// A command that ran without asking.
    @discardableResult
    func log(command: String, reason: String, source: String, exit: Int32, output: String, now: Date = Date()) -> CommandRecord {
        add(CommandRecord(id: UUID().uuidString, date: now, command: command, reason: reason, source: source, write: false, state: .done, exit: exit, output: output))
    }

    /// Pending becomes running; the caller then runs the command and calls `finish`.
    /// nil when the request was already answered or has lapsed.
    func approve(_ id: String) -> CommandRecord? {
        var approved: CommandRecord?
        change { records in
            guard let index = records.firstIndex(where: { $0.id == id }), records[index].state == .pending else { return [] }
            records[index].state = .running
            approved = records[index]
            return []
        }
        return approved
    }

    func finish(_ id: String, exit: Int32, output: String) {
        change { records in
            guard let index = records.firstIndex(where: { $0.id == id }), records[index].state == .running else { return [] }
            records[index].state = .done
            records[index].exit = exit
            records[index].output = output
            return [id]
        }
    }

    @discardableResult
    func deny(_ id: String) -> Bool {
        var denied = false
        change { records in
            guard let index = records.firstIndex(where: { $0.id == id }), records[index].state == .pending else { return [] }
            records[index].state = .denied
            denied = true
            return [id]
        }
        return denied
    }

    /// Lapses the requests nobody answered in time.
    func expire(now: Date = Date()) {
        change { records in
            var lapsed: [String] = []
            for index in records.indices where records[index].state == .pending && now.timeIntervalSince(records[index].date) >= Self.answerTime {
                records[index].state = .expired
                lapsed.append(records[index].id)
            }
            return lapsed
        }
    }

    /// The record once it is settled, or as it stands after `seconds`; nil for an unknown id.
    func wait(for id: String, seconds: TimeInterval) async -> CommandRecord? {
        guard seconds >= 0.05 else { return record(id) }
        let key = UUID()
        let alarm = Task {
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
            self.wake { $0 == key }
        }
        await withCheckedContinuation { (wake: CheckedContinuation<Void, Never>) in
            lock.lock()
            if let record = records.first(where: { $0.id == id }), !record.isSettled {
                waiters[key] = (id, wake)
                lock.unlock()
            } else {
                lock.unlock()
                wake.resume()
            }
        }
        alarm.cancel()
        return record(id)
    }

    private func add(_ record: CommandRecord) -> CommandRecord {
        change { records in
            records.append(record)
            if records.count > Self.kept { records.removeFirst(records.count - Self.kept) }
            return []
        }
        return record
    }

    /// Makes a change under the lock, then wakes whoever waits on the ids it settled.
    private func change(_ body: (inout [CommandRecord]) -> [String]) {
        lock.lock()
        let before = records
        let settled = body(&records)
        let changed = records != before
        let woken = waiters.filter { settled.contains($0.value.id) }
        woken.keys.forEach { waiters[$0] = nil }
        lock.unlock()
        woken.values.forEach { $0.wake.resume() }
        if changed { onChange?() }
    }

    private func wake(where matches: (UUID) -> Bool) {
        lock.lock()
        let woken = waiters.filter { matches($0.key) }
        woken.keys.forEach { waiters[$0] = nil }
        lock.unlock()
        woken.values.forEach { $0.wake.resume() }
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

/// The iPhones paired with this Mac, kept in the Keychain with their tokens.
enum PhoneStore {
    private static let account = "phones"

    static func load() -> [PhoneAccess.Phone] {
        guard let text = TokenStore.token(for: account), let phones = try? JSONDecoder().decode([PhoneAccess.Phone].self, from: Data(text.utf8)) else { return [] }
        return phones
    }

    static func save(_ phones: [PhoneAccess.Phone]) {
        guard !phones.isEmpty, let data = try? JSONEncoder().encode(phones) else { return TokenStore.remove(for: account) }
        TokenStore.save(String(decoding: data, as: UTF8.self), for: account)
    }
}
