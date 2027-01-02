import Foundation

// What the watch's web API sends. The firmware changes quickly, so everything is read
// leniently: a missing or oddly typed field becomes nil or a default, never a failure.

extension KeyedDecodingContainer {
    /// The value, or nil when it is missing or of another type.
    func lenient<T: Decodable>(_ key: Key) -> T? {
        try? decodeIfPresent(T.self, forKey: key)
    }

    /// Text that may arrive as a number, such as a chat's id.
    func text(_ key: Key) -> String? {
        if let text: String = lenient(key) { return text }
        if let number: Int = lenient(key) { return String(number) }
        return nil
    }
}

/// `GET /api/state`, as much of it as the app shows.
struct WatchState: Decodable, Equatable {
    var id: String?
    var name: String?
    var version: String?
    var freeHeap: Int?
    var network: String?
    var address: String?
    var hasKey: Bool?
    var macPaired: Bool?
    var macName: String?
    /// Whether its screen is off to save power.
    var asleep: Bool?
    /// What it answers to on the network, such as `lensface-1a2b.local`. Older firmware doesn't say.
    var host: String?
    /// The screen's brightness and the speaker's volume, 0 to 1, and the background as `#rrggbb`.
    var brightness: Double?
    var volume: Double?
    var background: String?

    private enum Keys: String, CodingKey { case device, config }
    private enum Config: String, CodingKey { case brightness, volume, cBg }
    private enum Device: String, CodingKey { case id, name, host, version, free_heap, net, has_key, mac, power }
    private enum Net: String, CodingKey { case sta_ssid, sta_ip }
    private enum Mac: String, CodingKey { case paired, name }
    private enum Power: String, CodingKey { case asleep }

    init(from decoder: Decoder) throws {
        // A setting never changed is not in the config, and has the value the watch starts with.
        let config = try? decoder.container(keyedBy: Keys.self).nestedContainer(keyedBy: Config.self, forKey: .config)
        brightness = config?.lenient(.brightness) ?? 0.8
        volume = config?.lenient(.volume) ?? 0.8
        background = config?.lenient(.cBg) ?? "#000000"
        guard let device = try? decoder.container(keyedBy: Keys.self).nestedContainer(keyedBy: Device.self, forKey: .device) else { return }
        id = device.text(.id)
        name = device.lenient(.name)
        host = device.lenient(.host)
        version = device.lenient(.version)
        freeHeap = device.lenient(.free_heap)
        hasKey = device.lenient(.has_key)
        if let net = try? device.nestedContainer(keyedBy: Net.self, forKey: .net) {
            network = net.lenient(.sta_ssid)
            address = net.lenient(.sta_ip)
        }
        if let mac = try? device.nestedContainer(keyedBy: Mac.self, forKey: .mac) {
            macPaired = mac.lenient(.paired)
            macName = mac.lenient(.name)
        }
        if let power = try? device.nestedContainer(keyedBy: Power.self, forKey: .power) {
            asleep = power.lenient(.asleep)
        }
    }
}

struct ChatSummary: Codable, Equatable, Identifiable {
    var id: String
    /// When the chat began, in seconds since 1970.
    var at: Int
    var title: String
    var turns: Int
    var bytes: Int

    private enum Keys: String, CodingKey { case id, at, title, turns, bytes }

    init(id: String, at: Int, title: String, turns: Int, bytes: Int) {
        (self.id, self.at, self.title, self.turns, self.bytes) = (id, at, title, turns, bytes)
    }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        guard let id = values.text(.id), !id.isEmpty else {
            throw DecodingError.dataCorruptedError(forKey: .id, in: values, debugDescription: "a chat needs an id")
        }
        self.id = id
        at = values.lenient(.at) ?? Int(id) ?? 0
        title = values.lenient(.title) ?? ""
        turns = values.lenient(.turns) ?? 0
        bytes = values.lenient(.bytes) ?? 0
    }

    var date: Date { Date(timeIntervalSince1970: TimeInterval(at)) }
}

/// One question and its answer.
struct ChatTurn: Codable, Equatable {
    var t: Int
    var q: String
    var a: String
    /// What the agent did on the way, such as "Searching: weather" or "mac: ls ~/Desktop".
    var tools: [String]

    private enum Keys: String, CodingKey { case t, q, a, tools }

    init(t: Int, q: String, a: String, tools: [String] = []) {
        (self.t, self.q, self.a, self.tools) = (t, q, a, tools)
    }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        t = values.lenient(.t) ?? 0
        q = values.lenient(.q) ?? ""
        a = values.lenient(.a) ?? ""
        tools = values.lenient(.tools) ?? []
    }
}

struct SkillSummary: Decodable, Equatable, Identifiable {
    var name: String
    var description: String
    var builtin: Bool
    var bytes: Int
    var id: String { name }

    private enum Keys: String, CodingKey { case name, description, builtin, bytes }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        name = try values.decode(String.self, forKey: .name)
        description = values.lenient(.description) ?? ""
        builtin = values.lenient(.builtin) ?? false
        bytes = values.lenient(.bytes) ?? 0
    }
}

struct Skill: Decodable, Equatable {
    var name: String
    var description: String
    var instructions: String
    var builtin: Bool

    private enum Keys: String, CodingKey { case name, description, instructions, builtin }

    init(name: String, description: String, instructions: String, builtin: Bool = false) {
        (self.name, self.description, self.instructions, self.builtin) = (name, description, instructions, builtin)
    }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        name = values.lenient(.name) ?? ""
        description = values.lenient(.description) ?? ""
        instructions = values.lenient(.instructions) ?? ""
        builtin = values.lenient(.builtin) ?? false
    }

    /// Lowercase letters, digits and dashes, at most 24 of them: the watch's rule for names.
    static func isValid(name: String) -> Bool {
        (1...24).contains(name.count) && name.allSatisfy { ("a"..."z").contains($0) || ("0"..."9").contains($0) || $0 == "-" }
    }
}

struct ScriptSummary: Decodable, Equatable, Identifiable {
    var name: String
    var description: String
    var bytes: Int
    /// The size of the script's icon in bytes, which changes when a new one is drawn; 0 without one.
    var icon: Int
    var id: String { name }

    private enum Keys: String, CodingKey { case name, description, bytes, icon }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        name = try values.decode(String.self, forKey: .name)
        description = values.lenient(.description) ?? ""
        bytes = values.lenient(.bytes) ?? 0
        icon = values.lenient(.icon) ?? 0
    }
}

/// What the watch says about drawing icons for scripts.
struct ScriptIcons: Decodable, Equatable {
    /// An image model is chosen on the watch's setup page, so it can draw icons.
    var model = false
    /// The scripts whose icon is being drawn or waits its turn.
    var drawing: [String] = []
    /// Why the last icon was not drawn.
    var error: String?

    private enum Keys: String, CodingKey { case model, drawing, error }

    init() {}

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        model = values.lenient(.model) ?? false
        drawing = values.lenient(.drawing) ?? []
        error = values.lenient(.error)
    }
}

/// `GET /api/scripts`: the stored scripts and what the one that runs is doing.
struct ScriptList: Decodable, Equatable {
    var scripts: [ScriptSummary] = []
    var running: String?
    var error: String?
    var log: [String] = []
    var icons = ScriptIcons()

    private enum Keys: String, CodingKey { case scripts, running, error, log, icons }

    init() {}

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        scripts = values.lenient(.scripts) ?? []
        running = values.lenient(.running)
        error = values.lenient(.error)
        log = values.lenient(.log) ?? []
        icons = values.lenient(.icons) ?? ScriptIcons()
    }
}

struct Script: Decodable, Equatable {
    var name: String
    var description: String
    var code: String

    private enum Keys: String, CodingKey { case name, description, code }

    init(name: String, description: String, code: String) {
        (self.name, self.description, self.code) = (name, description, code)
    }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        name = values.lenient(.name) ?? ""
        description = values.lenient(.description) ?? ""
        code = values.lenient(.code) ?? ""
    }
}

/// The wrappers around lists and single answers.
struct WatchReply: Decodable {
    var chats: [ChatSummary]?
    var turns: [ChatTurn]?
    var skills: [SkillSummary]?
    var code: String?
    var state: String?
    var name: String?
    var host: String?

    private enum Keys: String, CodingKey { case chats, turns, skills, code, state, name, host }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        chats = values.lenient(.chats)
        turns = values.lenient(.turns)
        skills = values.lenient(.skills)
        code = values.text(.code)
        state = values.lenient(.state)
        name = values.lenient(.name)
        host = values.lenient(.host)
    }
}
