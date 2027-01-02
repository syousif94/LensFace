import Foundation

// Checks the parts of the watch manager that need no window: the pairing code, the HTTP parser,
// the command runner and its read-only sandbox (with real commands), the states a request goes
// through, the Mac's server (over a real socket), and the decoding of what the watch sends.
//
//   xcrun swiftc -parse-as-library Sources/Core/*.swift Tests/ManagerChecks.swift -o /tmp/lensflash-manager-checks
//   /tmp/lensflash-manager-checks
//
// With a pretend watch running (`python3 Tests/fake-watch.py`), the same code can be driven
// against it, and then left listening for `fake-watch.py --run`:
//
//   /tmp/lensflash-manager-checks --watch 127.0.0.1:8099 [--serve 30]
//
// While it serves, write requests are approved after a second; a command that contains
// "deny-me" is denied instead.

func check(_ condition: @autoclosure () -> Bool, _ message: String, line: Int = #line) {
    guard condition() else {
        print("FAILED (line \(line)): \(message)")
        exit(1)
    }
}

func request(_ method: String, _ target: String, token: String? = "secret", body: [String: Any]? = nil) -> HTTPRequest {
    var text = "\(method) \(target) HTTP/1.1\r\nHost: mac\r\n"
    if let token { text += "Authorization: Bearer \(token)\r\n" }
    let data = body.map { try! JSONSerialization.data(withJSONObject: $0) } ?? Data()
    text += "Content-Length: \(data.count)\r\n\r\n"
    guard case .complete(let request) = HTTPRequest.parse(Data(text.utf8) + data) else { fatalError("the check's own request does not parse") }
    return request
}

/// A request over a real socket, as the watch makes it.
func fetch(port: UInt16, _ method: String, _ target: String, token: String?, body: [String: Any]? = nil) async throws -> (status: Int, json: [String: Any]) {
    var request = URLRequest(url: URL(string: "http://127.0.0.1:\(port)\(target)")!)
    request.httpMethod = method
    if let token { request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization") }
    if let body { request.httpBody = try JSONSerialization.data(withJSONObject: body) }
    let (data, response) = try await URLSession.shared.data(for: request)
    return ((response as! HTTPURLResponse).statusCode, (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:])
}

func listen(_ server: MacServer, preferred: UInt16) async -> UInt16? {
    await withCheckedContinuation { (found: CheckedContinuation<UInt16?, Never>) in
        server.onPort = { port in
            server.onPort = nil
            found.resume(returning: port)
        }
        server.start(preferred: preferred)
    }
}

@main
struct ManagerChecks {
    static func main() async throws {
        setvbuf(stdout, nil, _IOLBF, 0)
        let arguments = CommandLine.arguments
        if let flag = arguments.firstIndex(of: "--watch"), arguments.count > flag + 1 {
            let serve = arguments.firstIndex(of: "--serve").flatMap { arguments.count > $0 + 1 ? Double(arguments[$0 + 1]) : nil }
            try await drive(watch: arguments[flag + 1], serveFor: serve)
            return
        }
        pairing()
        parsing()
        decoding()
        screen()
        firmware()
        try storage()
        runner()
        await requests()
        await service()
        phones()
        try await server()
        print("LensFlash manager checks passed")
    }

    // MARK: - Pairing

    static func pairing() {
        // FNV-1a of "abc", worked by hand: ((((basis ^ 'a') * prime) ^ 'b') * prime ^ 'c') * prime.
        var hash: UInt64 = 0x811c9dc5
        for byte in [0x61, 0x62, 0x63] as [UInt64] { hash = ((hash ^ byte) * 0x01000193) % (1 << 32) }
        check(hash == 0x1A47_E90B, "FNV-1a of abc is the published value")
        check(Pairing.code(forToken: "abc") == "0331" && hash % 10000 == 331, "the code for abc is 0331, with its leading zero")
        check(Pairing.code(forToken: "") == String(format: "%04d", 0x811c9dc5 % 10000), "an empty token gives the offset basis")
        let token = Pairing.newToken()
        check(token.count == 64 && token.allSatisfy(\.isHexDigit) && token != Pairing.newToken(), "a token is 32 random bytes as hex")
        check(Pairing.sameToken("abc", "abc") && !Pairing.sameToken("abc", "abd") && !Pairing.sameToken("abc", "abcd") && !Pairing.sameToken("", "a"), "tokens compare whole")
        check(Pairing.split(address: "192.168.1.20:8099") == ("192.168.1.20", 8099) && Pairing.split(address: " 10.0.0.2 ") == ("10.0.0.2", nil), "an address may carry a port")
        check(Pairing.localAddress(toward: "127.0.0.1") == "127.0.0.1", "the Mac reaches the loopback from the loopback")
        check(Pairing.localAddress(toward: "127.0.0.1:8099") == "127.0.0.1", "the port is not part of the route")
        check(WatchClient.url(address: "10.0.0.5", path: "/api/chat", query: [("id", "a b&c=d/é+")])?.absoluteString == "http://10.0.0.5/api/chat?id=a%20b%26c%3Dd%2F%C3%A9%2B", "query values are percent-encoded")
        check(WatchClient.url(address: "10.0.0.5:8099", path: "/api/state")?.absoluteString == "http://10.0.0.5:8099/api/state", "a port is kept")
        check(WatchClient.url(address: "not an address", path: "/") == nil, "a bad address is refused")

        let found = DiscoveredWatch(name: "LensFace", txt: ["id": "a1b2c3d4e5f6", "v": "0.9.0", "paired": "1", "ip": "192.168.1.31"])
        check(found?.id == "a1b2c3d4e5f6" && found?.version == "0.9.0" && found?.paired == true && found?.address == "192.168.1.31", "a watch is read from its TXT record")
        check(DiscoveredWatch(name: "x", txt: ["id": "a", "ip": "10.0.0.9", "port": "8099"])?.address == "10.0.0.9:8099", "another port is honoured")
        let mac = DiscoveredMac(name: "Study", txt: MacAdvertisement.txt(id: "m1", name: "Study Mac", host: "Study-Mac.local", port: 47821))
        check(mac?.id == "m1" && mac?.name == "Study Mac" && mac?.address == "Study-Mac.local:47821", "a Mac is read from its TXT record")
        check(DiscoveredMac(name: "x", txt: ["id": "m1", "host": "a.local"]) == nil && DiscoveredMac(name: "x", txt: ["host": "a.local", "port": "1"]) == nil, "a record without id, host or port is no Mac")
        check(WatchClient.url(address: mac?.address ?? "", path: "/v1/phone/face")?.absoluteString == "http://Study-Mac.local:47821/v1/phone/face", "and is called by its name")
        check(PairingFlow.bonjourHost.hasSuffix(".local") && !PairingFlow.bonjourHost.contains(" "), "this Mac has a name on the network: \(PairingFlow.bonjourHost)")
        check(DiscoveredWatch(name: "x", txt: ["id": "a"]) == nil && DiscoveredWatch(name: "x", txt: ["ip": "10.0.0.9"]) == nil, "a record without id or address is no watch")
    }

    // MARK: - HTTP

    static func parsing() {
        let body = #"{"command":"ls","write":false}"#
        let text = "POST /v1/run?id=a%20b&wait=25&flag HTTP/1.1\r\nHost: mac\r\nAuthorization: Bearer  tok123 \r\ncontent-length: \(body.utf8.count)\r\n\r\n\(body)"
        guard case .complete(let parsed) = HTTPRequest.parse(Data(text.utf8)) else { return check(false, "a whole request parses") }
        check(parsed.method == "POST" && parsed.path == "/v1/run", "method and path")
        check(parsed.query == ["id": "a b", "wait": "25", "flag": ""], "query values are decoded")
        check(parsed.headers["host"] == "mac" && parsed.bearerToken == "tok123", "headers are found whatever their case")
        check(parsed.body == Data(body.utf8), "the body is as long as Content-Length says")

        let bytes = Data(text.utf8)
        for cut in [0, 10, text.utf8.count - body.utf8.count - 2, bytes.count - 1] {
            check(HTTPRequest.parse(bytes.prefix(cut)) == .incomplete, "a request cut at \(cut) waits for the rest")
        }
        // A slice of a larger buffer, and bytes after the body, change nothing.
        let padded = Data("xx".utf8) + bytes + Data("extra".utf8)
        check(HTTPRequest.parse(padded.dropFirst(2)) == .complete(parsed), "only Content-Length bytes are the body")

        guard case .complete(let plain) = HTTPRequest.parse(Data("GET / HTTP/1.1\r\n\r\n".utf8)) else { return check(false, "a request without headers parses") }
        check(plain.method == "GET" && plain.body.isEmpty && plain.bearerToken == nil && plain.query.isEmpty, "no headers, no body, no token")
        func invalid(_ text: String) -> Bool {
            if case .invalid = HTTPRequest.parse(Data(text.utf8)) { return true }
            return false
        }
        check(invalid("hello\r\n\r\n") && invalid("GET / SPDY/3\r\n\r\n") && invalid("GET nowhere HTTP/1.1\r\n\r\n"), "nonsense is refused")
        check(invalid("POST / HTTP/1.1\r\nContent-Length: many\r\n\r\n") && invalid("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n"), "a bad length is refused")
        check(invalid("POST / HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n"), "a huge body is refused before it arrives")
        check(invalid("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"), "chunked bodies are refused")
        check(invalid(String(repeating: "a", count: HTTPRequest.headerLimit + 1)), "endless headers are refused")
        check(HTTPRequest.parse(Data("GET / HTTP/1.1\r\nAuthorization: Basic abc\r\n\r\n".utf8)) != .incomplete, "another kind of authorization still parses")

        let response = String(decoding: HTTPResponse.failure(401, "no").serialized(), as: UTF8.self)
        check(response.hasPrefix("HTTP/1.1 401 Unauthorized\r\n") && response.contains("Connection: close\r\n") && response.contains("Content-Length: 14\r\n") && response.hasSuffix("\r\n\r\n{\"error\":\"no\"}"), "a response says its length and that it closes")
    }

    // MARK: - What the watch sends

    static func decoding() {
        func decode<T: Decodable>(_ text: String) -> T? { try? JSONDecoder().decode(T.self, from: Data(text.utf8)) }

        let state: WatchState? = decode(#"{"config":{"x":1},"device":{"id":"a1b2c3d4e5f6","name":"LensFace","version":"0.9.0","free_heap":123456,"net":{"sta_ssid":"Home","sta_ip":"192.168.1.31","rssi":-50},"has_key":true,"models":{},"update":{},"mac":{"paired":true,"name":"Studio"}}}"#)
        check(state?.id == "a1b2c3d4e5f6" && state?.name == "LensFace" && state?.version == "0.9.0" && state?.freeHeap == 123456, "the device is read")
        check(state?.network == "Home" && state?.address == "192.168.1.31" && state?.hasKey == true && state?.macPaired == true && state?.macName == "Studio", "its network, key and Mac are read")
        let sparse: WatchState? = decode(#"{"device":{"version":7,"net":"down","has_key":false}}"#)
        check(sparse != nil && sparse?.version == nil && sparse?.network == nil && sparse?.hasKey == false && sparse?.id == nil, "missing and odd fields are left out, not failed on")
        let empty: WatchState? = decode("{}")
        check(empty != nil && empty?.id == nil, "a state without a device still decodes")
        let dozing: WatchState? = decode(#"{"device":{"power":{"asleep":true,"now":null}}}"#)
        check(dozing?.asleep == true && state?.asleep == nil, "a sleeping watch says so")

        let chats: WatchReply? = decode(#"{"ok":true,"chats":[{"id":"1767225600","at":1767225600,"title":"first question…","turns":3,"bytes":812},{"id":1767225700}]}"#)
        check(chats?.chats?.count == 2 && chats?.chats?[0] == ChatSummary(id: "1767225600", at: 1_767_225_600, title: "first question…", turns: 3, bytes: 812), "the chat list is read")
        check(chats?.chats?[1].id == "1767225700" && chats?.chats?[1].at == 1_767_225_700 && chats?.chats?[1].title == "", "a numeric id and missing fields are allowed")
        let chat: WatchReply? = decode(#"{"ok":true,"id":1767225600,"turns":[{"t":1767225600,"q":"what the user said","a":"what the agent answered","tools":["Searching: weather","mac: ls ~/Desktop"]},{"q":"more"}]}"#)
        check(chat?.turns?.first == ChatTurn(t: 1_767_225_600, q: "what the user said", a: "what the agent answered", tools: ["Searching: weather", "mac: ls ~/Desktop"]), "a chat's turns are read")
        check(chat?.turns?.last == ChatTurn(t: 0, q: "more", a: ""), "a turn may lack its answer and tools")

        let skills: WatchReply? = decode(#"{"ok":true,"skills":[{"name":"timer","description":"Timers","builtin":true,"bytes":40},{"name":"coffee","description":"Brewing","builtin":false,"bytes":90}]}"#)
        check(skills?.skills?.map(\.name) == ["timer", "coffee"] && skills?.skills?.first?.builtin == true && skills?.skills?.last?.bytes == 90, "the skill list is read")
        let skill: Skill? = decode(#"{"ok":true,"name":"coffee","description":"Brewing","instructions":"Use 60 g per litre.","builtin":false}"#)
        check(skill == Skill(name: "coffee", description: "Brewing", instructions: "Use 60 g per litre."), "a skill is read")
        check(Skill.isValid(name: "pour-over-2") && !Skill.isValid(name: "Pour") && !Skill.isValid(name: "a b") && !Skill.isValid(name: "") && !Skill.isValid(name: String(repeating: "a", count: 25)) && !Skill.isValid(name: "café"), "skill names follow the watch's rule")

        let scripts: ScriptList? = decode(#"{"ok":true,"scripts":[{"name":"blink","description":"Blink","bytes":120}],"running":null,"error":null,"log":["line"]}"#)
        check(scripts?.scripts.map(\.name) == ["blink"] && scripts?.running == nil && scripts?.error == nil && scripts?.log == ["line"], "the script list is read while nothing runs")
        let busy: ScriptList? = decode(#"{"ok":true,"scripts":[],"running":"blink","error":"line 3: oops"}"#)
        check(busy?.running == "blink" && busy?.error == "line 3: oops" && busy?.log == [], "and while a script runs")
        check(scripts?.scripts.first?.icon == 0 && scripts?.icons == ScriptIcons(), "a watch that knows no icons has none")
        let drawn: ScriptList? = decode(#"{"ok":true,"scripts":[{"name":"blink","description":"Blink","bytes":120,"icon":5120}],"icons":{"model":true,"drawing":["dice"],"error":"No icon for dice: out of credit"}}"#)
        check(drawn?.scripts.first?.icon == 5120 && drawn?.icons.model == true && drawn?.icons.drawing == ["dice"] && drawn?.icons.error == "No icon for dice: out of credit", "the icons and what is being drawn are read")
        let script: Script? = decode(#"{"ok":true,"name":"blink","description":"Blink","code":"loop { }"}"#)
        check(script == Script(name: "blink", description: "Blink", code: "loop { }"), "a script is read")

        let pair: WatchReply? = decode(#"{"ok":true,"code":"0331"}"#)
        let numeric: WatchReply? = decode(#"{"ok":true,"code":1234}"#)
        let waiting: WatchReply? = decode(#"{"ok":true,"state":"waiting"}"#)
        check(pair?.code == "0331" && numeric?.code == "1234" && waiting?.state == "waiting", "pairing answers are read")
    }

    // MARK: - The screen

    static func screen() {
        func frame(_ width: Int, _ height: Int, _ runs: [(Int, UInt8, UInt8, UInt8)]) -> Data {
            var data = Data("LFS1".utf8) + Data([UInt8(width & 255), UInt8(width >> 8), UInt8(height & 255), UInt8(height >> 8)])
            for (count, red, green, blue) in runs { data += Data([UInt8(count & 255), UInt8(count >> 8), red, green, blue]) }
            return data
        }
        func failure(_ data: Data) -> ScreenFrame.Failure? {
            do { _ = try ScreenFrame.decode(data); return nil } catch { return error as? ScreenFrame.Failure }
        }

        // Three by two: a run may end a row and carry on into the next.
        let small = try? ScreenFrame.decode(frame(3, 2, [(2, 255, 0, 0), (3, 0, 255, 0), (1, 1, 2, 3)]))
        check(small?.width == 3 && small?.height == 2, "the size is read, low byte first")
        check(small.map { [UInt8]($0.rgba) } == [255, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255,
                                                 0, 255, 0, 255, 0, 255, 0, 255, 1, 2, 3, 255], "runs fill rows left to right, top to bottom, opaque")
        check((try? ScreenFrame.decode(frame(3, 2, [(0, 9, 9, 9), (6, 7, 7, 7), (0, 9, 9, 9)])))?.rgba.first == 7, "an empty run adds nothing")

        // The watch's own size, in runs longer than a byte and at the limit of a count.
        let pixels = 466 * 466
        let whole = try? ScreenFrame.decode(frame(466, 466, [(65535, 0, 0, 0), (65535, 10, 20, 30), (65535, 0, 0, 0), (pixels - 3 * 65535, 255, 255, 255)]))
        check(whole?.width == 466 && whole?.height == 466 && whole?.rgba.count == pixels * 4, "a whole screen decodes")
        check(whole.map { [UInt8]($0.rgba[(65535 * 4)..<(65535 * 4 + 4)]) } == [10, 20, 30, 255] && whole?.rgba.last == 255, "with its runs in their places")
        // A slice of a larger buffer reads the same.
        let padded = Data("xx".utf8) + frame(1, 1, [(1, 4, 5, 6)])
        check((try? ScreenFrame.decode(padded.dropFirst(2))).map { [UInt8]($0.rgba) } == [4, 5, 6, 255], "a slice decodes like the whole")

        check(failure(Data()) == .notAFrame && failure(Data("LFS1".utf8)) == .notAFrame && failure(Data("LFS1\u{1}\u{0}\u{1}".utf8)) == .notAFrame, "a body too short for a header is no frame")
        check(failure(Data("LFS2".utf8) + frame(1, 1, [(1, 0, 0, 0)]).dropFirst(4)) == .notAFrame && failure(Data(#"{"error":"asleep"}"#.utf8)) == .notAFrame, "nor is anything that does not start with LFS1")
        check(failure(frame(0, 466, [])) == .badSize && failure(frame(466, 0, [])) == .badSize, "a side of zero is refused")
        check(failure(frame(ScreenFrame.maxSide + 1, 1, [])) == .badSize && failure(frame(65535, 65535, [(1, 0, 0, 0)])) == .badSize, "a huge size is refused before any memory is taken")
        check(failure(frame(3, 2, [(5, 1, 1, 1)])) == .truncated && failure(frame(3, 2, [])) == .truncated, "runs that stop short are refused")
        check(failure(frame(3, 2, [(6, 1, 1, 1)]).dropLast(2)) == .truncated && failure(frame(3, 2, [(6, 1, 1, 1)]) + Data([1])) == .truncated, "so is a run cut in the middle")
        check(failure(frame(3, 2, [(7, 1, 1, 1)])) == .tooManyPixels && failure(frame(3, 2, [(6, 1, 1, 1), (1, 2, 2, 2)])) == .tooManyPixels, "runs that overflow the picture are refused")
        check(failure(frame(2, 2, [(65535, 1, 1, 1), (65535, 1, 1, 1)])) == .tooManyPixels, "however long they claim to be")
    }

    // MARK: - Firmware files

    static func firmware() {
        let app = Data([0xE9]) + Data(repeating: 0, count: 0x20000)
        check(FirmwareImage.problem(forWiFi: app) == nil, "an app image may be sent")
        var full = app
        full[0x8000] = 0xAA
        full[0x8001] = 0x50
        check(FirmwareImage.problem(forWiFi: full)?.contains("whole-flash") == true, "the whole-flash image is told apart by its partition table")
        check(FirmwareImage.problem(forWiFi: (Data("xx".utf8) + full).dropFirst(2))?.contains("whole-flash") == true, "in a slice too")
        check(FirmwareImage.problem(forWiFi: Data()) != nil && FirmwareImage.problem(forWiFi: Data([0xE9, 0, 0])) != nil, "an empty or tiny file is refused")
        check(FirmwareImage.problem(forWiFi: Data(repeating: 0x7F, count: 4096)) != nil, "so is a file that does not begin like an image")
        check(FirmwareImage.problem(forWiFi: Data([0xE9]) + Data(count: FirmwareImage.largestApp)) != nil, "and one too large for the watch")
    }

    // MARK: - Files

    static func storage() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lensflash-checks-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        check(AppFiles.fileName("../../etc/passwd") == "etcpasswd" && AppFiles.fileName("1767225600") == "1767225600" && AppFiles.fileName("/") == "unnamed", "names from the watch cannot leave their folder")

        let archive = ChatArchive(root: root, watchID: "a1b2c3d4e5f6")
        let old = ChatSummary(id: "100", at: 100, title: "old", turns: 1, bytes: 50)
        var new = ChatSummary(id: "200", at: 200, title: "new", turns: 1, bytes: 60)
        check(archive.all().isEmpty && archive.needsFetch(old), "an empty archive wants everything")
        try archive.save(StoredChat(summary: old, turns: [ChatTurn(t: 100, q: "q", a: "a")]))
        try archive.save(StoredChat(summary: new, turns: [ChatTurn(t: 200, q: "q2", a: "a2", tools: ["mac: ls"])]))
        check(archive.all().map(\.id) == ["200", "100"] && archive.all().first?.turns.first?.tools == ["mac: ls"], "chats come back newest first")
        check(!archive.needsFetch(old) && !archive.needsFetch(new), "a saved chat is not fetched again")
        new.turns = 2
        check(archive.needsFetch(new), "more turns mean a fetch")
        new.turns = 1
        new.bytes = 61
        check(archive.needsFetch(new), "another size means a fetch")
        archive.remove("100")
        check(archive.all().map(\.id) == ["200"], "a removed chat is gone")
        check(ChatArchive(root: root, watchID: "ffffffffffff").all().isEmpty, "each watch has its own chats")

        let file = root.appendingPathComponent("commands.json")
        let saved = RunRequests()
        saved.log(command: "ls", reason: "", source: "chat", exit: 0, output: "a\n")
        saved.ask(command: "touch x", reason: "tidy", source: "cleanup", write: true)
        CommandLogFile.save(saved.all(), to: file)
        let restored = RunRequests()
        restored.restore(CommandLogFile.load(from: file))
        check(restored.all().map(\.command) == ["ls", "touch x"] && restored.all().map(\.state) == [.done, .expired], "the log comes back, and what still waited has lapsed")
        check(CommandLogFile.load(from: root.appendingPathComponent("none.json")).isEmpty, "no log file is an empty log")
    }

    // MARK: - Commands

    static func runner() {
        // A pretend home, so the secrets the sandbox hides can be made up.
        let home = FileManager.default.temporaryDirectory.appendingPathComponent("lensflash-home-\(UUID().uuidString)").path
        defer { try? FileManager.default.removeItem(atPath: home) }
        for folder in [".ssh", "Documents", "Private/deep", ".config/gh"] {
            try! FileManager.default.createDirectory(atPath: home + "/" + folder, withIntermediateDirectories: true)
        }
        for (file, text) in [(".ssh/id_test", "PRIVATE KEY"), ("Documents/note.txt", "one two\nthree four\n"), ("Private/deep/diary.txt", "dear diary"), (".netrc", "password"), (".config/gh/hosts.yml", "oauth")] {
            try! text.write(toFile: home + "/" + file, atomically: true, encoding: .utf8)
        }
        let profile = CommandRunner.readOnlyProfile(home: home, unreadable: ["~/Private", " ", "relative"])
        check(profile.hasPrefix("(version 1)(allow default)(deny file-write*)") && profile.contains("(deny network*)(deny appleevent-send)(deny lsopen)"), "the profile refuses writes, the network, AppleScript and opening")
        check(CommandRunner.realPath("/tmp/not-there/x") == "/private/tmp/not-there/x" && CommandRunner.realPath("/") == "/", "links are followed as far as the path exists")
        check(profile.contains("(subpath \"\(home)/.ssh\")") && profile.contains("(subpath \"/private\(home)/.ssh\")") && profile.contains("(literal \"\(home)/.netrc\")") && profile.contains("(subpath \"\(home)/Private\")") && !profile.contains("relative"), "and hides the secrets and the user's folders")
        check(CommandRunner.readOnlyProfile(home: "/Users/a\"b").contains(#"/Users/a\"b/.ssh"#), "a quote in a path cannot end the profile's string")
        func sandboxed(_ command: String) -> CommandRunner.Result {
            CommandRunner.run(command, profile: profile, timeLimit: 20, home: home)
        }

        let pipeline = sandboxed("ls Documents | sed 's/note/memo/' | awk '{ print toupper($0) }'; grep -c two Documents/note.txt; pwd")
        check(pipeline == .init(exit: 0, output: "MEMO.TXT\n1\n\(home)\n"), "ls, sed, awk and grep work in the sandbox, from the home folder: \(pipeline)")
        check(sandboxed("cat; echo end") == .init(exit: 0, output: "end\n"), "nothing can be typed at a command")
        check(sandboxed("echo out; echo err >&2; exit 3") == .init(exit: 3, output: "out\nerr\n"), "errors are in the output, and the exit status is the command's")
        check(sandboxed("echo $PATH").output == CommandRunner.searchPath + "\n", "the search path is the usual one")

        let target = home + "/Documents/written.txt"
        let write = sandboxed("echo hacked > Documents/written.txt")
        check(write.exit != 0 && !FileManager.default.fileExists(atPath: target), "the sandbox stops a write: \(write)")
        let others = sandboxed("touch Documents/touched.txt; rm Documents/note.txt; mkdir Documents/new; mv Documents/note.txt Documents/moved.txt")
        check(others.exit != 0 && !FileManager.default.fileExists(atPath: home + "/Documents/touched.txt") && FileManager.default.fileExists(atPath: home + "/Documents/note.txt") && !FileManager.default.fileExists(atPath: home + "/Documents/new"), "and touch, rm, mkdir and mv: \(others)")
        check(sandboxed("echo quiet > /dev/null && echo fine") == .init(exit: 0, output: "fine\n"), "/dev/null can still be written")

        let secret = sandboxed("cat ~/.ssh/id_test")
        check(secret.exit != 0 && !secret.output.contains("PRIVATE KEY"), "the sandbox hides ~/.ssh: \(secret)")
        let more = sandboxed("cat ~/.netrc ~/.config/gh/hosts.yml ~/Private/deep/diary.txt; ls ~/Private")
        check(more.exit != 0 && !more.output.contains("password") && !more.output.contains("oauth") && !more.output.contains("dear diary"), "and .netrc, gh's tokens and the user's folders: \(more)")
        check(sandboxed("cat ~/Documents/note.txt").output == "one two\nthree four\n", "other files are read")

        let unsandboxed = CommandRunner.run("echo ok > Documents/written.txt && cat ~/.ssh/id_test", profile: nil, timeLimit: 20, home: home)
        check(unsandboxed == .init(exit: 0, output: "PRIVATE KEY") && FileManager.default.fileExists(atPath: target), "an approved command runs without the sandbox: \(unsandboxed)")

        var started = Date()
        let slow = CommandRunner.run("echo before; sleep 30 | cat; echo after", profile: profile, timeLimit: 1, home: home, grace: 1)
        check(slow.timedOut && slow.exit != 0 && slow.output.hasPrefix("before\n") && slow.output.contains("[Stopped: the command ran longer than the 1 seconds") && !slow.output.contains("after"), "a command over its time is stopped, and says so: \(slow)")
        check(Date().timeIntervalSince(started) < 4, "and is stopped promptly")
        started = Date()
        let stubborn = CommandRunner.run("trap '' TERM; sleep 30", profile: nil, timeLimit: 1, home: home, grace: 1)
        check(stubborn.timedOut && stubborn.exit == 128 + SIGKILL && Date().timeIntervalSince(started) < 5, "one that ignores the request is killed: \(stubborn)")
        started = Date()
        let left = CommandRunner.run("(sleep 3 &) ; echo started", profile: nil, timeLimit: 20, home: home)
        check(left == .init(exit: 0, output: "started\n") && Date().timeIntervalSince(started) < 2, "something left in the background does not hold up the answer: \(left)")

        let long = sandboxed("seq 1 5000")
        let whole = (1...5000).map { "\($0)\n" }.joined()
        check(long.exit == 0 && long.output == "[Output cut: these are the last 6000 of \(whole.count) characters.]\n" + whole.suffix(6000), "long output keeps its end and says it was cut")
        check(CommandRunner.cut("short") == "short" && CommandRunner.cut(String(repeating: "é", count: 6000)).count == 6000, "output within the limit is whole")
        check(CommandRunner.run("exit 0", profile: "(not a profile", timeLimit: 5, home: home).exit != 0, "a broken profile runs nothing")
    }

    // MARK: - Requests

    static func requests() async {
        let requests = RunRequests()
        let changes = Counter()
        requests.onChange = { changes.add() }
        let first = requests.ask(command: "touch a", reason: "to test", source: "chat", write: true)
        check(requests.record(first.id)?.state == .pending && first.status == "pending" && changes.value == 1, "a request starts pending")
        let approved = requests.approve(first.id)
        check(approved?.state == .running && approved?.status == "pending" && requests.approve(first.id) == nil, "approved once: it runs, and the watch still hears pending")
        check(!requests.deny(first.id), "a running command cannot be denied")
        requests.finish(first.id, exit: 2, output: "no")
        let done = requests.record(first.id)
        check(done?.state == .done && done?.status == "done" && done?.exit == 2 && done?.output == "no" && done?.isSettled == true, "approve leads to done, with the result")
        requests.finish(first.id, exit: 0, output: "again")
        check(requests.record(first.id)?.output == "no", "a finished command stays finished")

        let second = requests.ask(command: "touch b", reason: "", source: "cleanup", write: true)
        check(requests.deny(second.id) && requests.record(second.id)?.status == "denied" && requests.approve(second.id) == nil && !requests.deny(second.id), "deny leads to denied, for good")

        let now = Date()
        let third = requests.ask(command: "touch c", reason: "", source: "chat", write: true, now: now)
        requests.expire(now: now.addingTimeInterval(RunRequests.answerTime - 1))
        check(requests.record(third.id)?.state == .pending, "a request waits five minutes")
        requests.expire(now: now.addingTimeInterval(RunRequests.answerTime))
        check(requests.record(third.id)?.status == "expired" && requests.approve(third.id) == nil && !requests.deny(third.id), "then it lapses, and cannot be approved late")
        check(requests.record(first.id)?.state == .done && requests.record(second.id)?.state == .denied, "lapsing leaves settled requests alone")

        // Waiting: returns when the state settles, or when the time is up.
        let fourth = requests.ask(command: "touch d", reason: "", source: "chat", write: true)
        var started = Date()
        let still = await requests.wait(for: fourth.id, seconds: 0.3)
        let waited = Date().timeIntervalSince(started)
        check(still?.state == .pending && waited >= 0.25 && waited < 2, "waiting gives up after its time: \(waited)")
        started = Date()
        Task.detached {
            try? await Task.sleep(nanoseconds: 200_000_000)
            _ = requests.approve(fourth.id)
            try? await Task.sleep(nanoseconds: 200_000_000)
            requests.finish(fourth.id, exit: 0, output: "made")
        }
        let finished = await requests.wait(for: fourth.id, seconds: 10)
        check(finished?.state == .done && finished?.output == "made" && Date().timeIntervalSince(started) < 3, "waiting ends when the command has run, not when it is approved")
        started = Date()
        let settled = await requests.wait(for: fourth.id, seconds: 10)
        check(settled?.state == .done && Date().timeIntervalSince(started) < 1, "a settled request answers at once")
        let unknown = await requests.wait(for: "nothing", seconds: 10)
        check(unknown == nil, "an unknown request is nil")
        let fifth = requests.ask(command: "touch e", reason: "", source: "chat", write: true)
        Task.detached {
            try? await Task.sleep(nanoseconds: 200_000_000)
            requests.deny(fifth.id)
        }
        let refused = await requests.wait(for: fifth.id, seconds: 10)
        check(refused?.state == .denied, "waiting ends on a denial")
        let sixth = requests.ask(command: "touch f", reason: "", source: "chat", write: true)
        Task.detached {
            try? await Task.sleep(nanoseconds: 200_000_000)
            requests.expire(now: Date().addingTimeInterval(RunRequests.answerTime))
        }
        let lapsed = await requests.wait(for: sixth.id, seconds: 10)
        check(lapsed?.state == .expired, "and when the request lapses")

        let full = RunRequests()
        for index in 0..<RunRequests.kept + 20 { full.log(command: "echo \(index)", reason: "", source: "chat", exit: 0, output: "") }
        check(full.all().count == RunRequests.kept && full.all().first?.command == "echo 20" && full.all().last?.command == "echo \(RunRequests.kept + 19)", "the log keeps the newest 500")
    }

    // MARK: - The service

    static func service() async {
        let service = MacService()
        let asked = Counter()
        service.onPending = { _ in asked.add() }
        let scratch = FileManager.default.temporaryDirectory.appendingPathComponent("lensflash-service-\(UUID().uuidString).txt").path
        defer { try? FileManager.default.removeItem(atPath: scratch) }

        var answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo hi", "write": false]))
        check(answer.status == 401, "nothing is answered while no watch is paired")
        service.settings.token = "secret"
        answer = await service.handle(request("POST", "/v1/run", token: "wrong!", body: ["command": "echo hi", "write": false]))
        check(answer.status == 401 && service.requests.all().isEmpty, "another token is refused")
        answer = await service.handle(request("POST", "/v1/run", token: nil, body: ["command": "echo hi", "write": false]))
        check(answer.status == 401, "no token is refused")
        answer = await service.handle(request("GET", "/v1/other"))
        check(answer.status == 404, "other addresses are not found")
        answer = await service.handle(request("POST", "/v1/run", body: ["write": false]))
        check(answer.status == 400, "a request needs a command")

        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo hi | sed s/hi/ho/", "write": false, "reason": "r", "source": "chat"]))
        check(answer.status == 200 && answer.json["status"] as? String == "done" && answer.json["exit"] as? Int == 0 && answer.json["output"] as? String == "ho\n", "a read-only command runs at once: \(answer.json)")
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo x > '\(scratch)'", "write": false]))
        check(answer.json["status"] as? String == "done" && answer.json["exit"] as? Int != 0 && !FileManager.default.fileExists(atPath: scratch), "and cannot write, whatever it claims")
        check(service.requests.all().map(\.state) == [.done, .done] && service.requests.all().first?.reason == "r" && asked.value == 0, "both are in the log, and nobody was asked")

        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo x > '\(scratch)' && echo wrote", "write": true, "reason": "to test", "source": "blink"]))
        guard answer.json["status"] as? String == "pending", let id = answer.json["id"] as? String else { return check(false, "a write waits for the user: \(answer.json)") }
        check(asked.value == 1 && service.requests.record(id)?.source == "blink" && !FileManager.default.fileExists(atPath: scratch), "the user is asked, and nothing has run")
        answer = await service.handle(request("GET", "/v1/run?id=\(id)"))
        check(answer.status == 200 && answer.json["status"] as? String == "pending", "the watch hears pending")
        var started = Date()
        answer = await service.handle(request("GET", "/v1/run?id=\(id)&wait=0.4"))
        check(answer.json["status"] as? String == "pending" && Date().timeIntervalSince(started) >= 0.3, "and can wait for an answer")
        Task.detached {
            try? await Task.sleep(nanoseconds: 300_000_000)
            service.approve(id)
        }
        started = Date()
        answer = await service.handle(request("GET", "/v1/run?id=\(id)&wait=25"))
        check(answer.json["status"] as? String == "done" && answer.json["exit"] as? Int == 0 && answer.json["output"] as? String == "wrote\n" && Date().timeIntervalSince(started) < 5, "approved: it runs outside the sandbox and the waiting watch gets the result: \(answer.json)")
        check(FileManager.default.fileExists(atPath: scratch), "and the write happened")

        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo unmarked"]))
        guard answer.json["status"] as? String == "pending", let second = answer.json["id"] as? String else { return check(false, "a command not marked read-only is treated as a write") }
        service.deny(second)
        answer = await service.handle(request("GET", "/v1/run?id=\(second)&wait=25"))
        check(answer.json["status"] as? String == "denied" && answer.json["output"] == nil, "denied is denied")
        service.approve(second)
        check(service.requests.record(second)?.state == .denied, "and stays denied")
        answer = await service.handle(request("GET", "/v1/run?id=nothing&wait=25"))
        check(answer.status == 404, "an unknown id is not found")
        answer = await service.handle(request("GET", "/v1/run"))
        check(answer.status == 404, "as is none at all")

        // Asking about reads too: the read waits, and is still sandboxed once approved.
        service.settings.askBeforeReads = true
        try? FileManager.default.removeItem(atPath: scratch)
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo x > '\(scratch)'; echo tried", "write": false]))
        guard answer.json["status"] as? String == "pending", let third = answer.json["id"] as? String else { return check(false, "reads wait too when the user wants that") }
        service.approve(third)
        answer = await service.handle(request("GET", "/v1/run?id=\(third)&wait=25"))
        check(answer.json["status"] as? String == "done" && !FileManager.default.fileExists(atPath: scratch), "an approved read stays read-only: \(answer.json)")
        service.settings.askBeforeReads = false

        // The user's own folders are hidden from reads.
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("lensflash-hidden-\(UUID().uuidString)").path
        try! FileManager.default.createDirectory(atPath: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(atPath: folder) }
        try! "hidden words".write(toFile: folder + "/file.txt", atomically: true, encoding: .utf8)
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "cat '\(folder)/file.txt'", "write": false]))
        check(answer.json["output"] as? String == "hidden words", "a folder is readable until the user hides it")
        service.settings.unreadable = [folder]
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "cat '\(folder)/file.txt'", "write": false]))
        check(answer.json["exit"] as? Int != 0 && (answer.json["output"] as? String)?.contains("hidden words") == false, "then it is not: \(answer.json)")

        service.readOnlyTimeLimit = 1
        started = Date()
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "sleep 30", "write": false]))
        check(answer.json["status"] as? String == "done" && (answer.json["output"] as? String)?.contains("[Stopped") == true && Date().timeIntervalSince(started) < 5, "a slow read is stopped")

        service.settings.enabled = false
        answer = await service.handle(request("POST", "/v1/run", body: ["command": "echo hi", "write": false]))
        check(answer.status == 403 && answer.json["error"] as? String == "Mac access is switched off in LensFlash", "switched off, nothing runs")
        answer = await service.handle(request("GET", "/v1/run?id=\(id)"))
        check(answer.json["status"] as? String == "done", "but an earlier result can still be read")
    }

    // MARK: - iPhones

    static func phones() {
        let service = MacService()
        service.settings.token = "secret"
        let phones = service.phones
        phones.macName = "Test Mac"
        let changes = Counter()
        phones.onChange = { changes.add() }
        let token = Pairing.newToken()
        func ask(_ method: String, _ path: String, token: String? = nil, body: [String: Any]? = nil) -> HTTPResponse {
            phones.handle(request(method, path, token: token, body: body))
        }

        check(Pairing.isToken(token) && !Pairing.isToken("short") && !Pairing.isToken(String(repeating: "a", count: 31) + "-"), "a token is 32 to 128 letters and digits")
        check(ask("GET", "/v1/phone/face", token: token).status == 401, "an iPhone nobody let in is refused")
        check(ask("GET", "/v1/phone/face", token: "secret").status == 401, "the watch's token is not an iPhone's")
        check(ask("POST", "/v1/phone/pair", body: ["id": "phone-1", "name": "Pocket", "token": "short"]).status == 400, "a short token is refused")
        check(ask("GET", "/v1/phone/pair", token: token).json["state"] as? String == "none", "nothing was asked yet")

        var answer = ask("POST", "/v1/phone/pair", body: ["id": "phone-1", "name": "Pocket\n iPhone", "token": token])
        check(answer.status == 200 && answer.json["code"] as? String == Pairing.code(forToken: token) && answer.json["mac"] as? String == "Test Mac", "asking answers with the code and the Mac's name")
        check(phones.waiting?.phone.name == "Pocket iPhone" && phones.waiting?.code == Pairing.code(forToken: token) && changes.value == 1, "the request waits for the user")
        check(ask("GET", "/v1/phone/pair", token: token).json["state"] as? String == "waiting", "and says so")
        check(ask("GET", "/v1/phone/face", token: token).status == 401, "asking is not being let in")

        phones.answer(false)
        check(ask("GET", "/v1/phone/pair", token: token).json["state"] as? String == "declined" && phones.waiting == nil && phones.all.isEmpty, "a no is a no")
        phones.answer(true)
        check(phones.all.isEmpty, "and cannot be turned into a yes")

        _ = ask("POST", "/v1/phone/pair", body: ["id": "phone-1", "name": "Pocket", "token": token])
        phones.answer(true)
        check(ask("GET", "/v1/phone/pair", token: token).json["state"] as? String == "paired" && phones.all.map(\.name) == ["Pocket"] && phones.waiting == nil, "a yes pairs")
        answer = ask("GET", "/v1/phone/face", token: token)
        check(answer.status == 200 && answer.json["mac"] as? String == "Test Mac" && answer.json["face"] == nil, "a Mac without a watch hands none over")

        let face = SharedFace(id: "a1b2c3d4e5f6", name: "LensFace", address: "10.0.0.7", token: Pairing.newToken(), mac: "Test Mac", at: 1_800_000_000)
        phones.face = face
        answer = ask("GET", "/v1/phone/face", token: token)
        check((answer.json["face"] as? [String: Any]).flatMap(SharedFace.init) == face, "the watch's pairing is handed over whole")
        check(SharedFace(["id": "a", "token": "short"]) == nil && SharedFace(["token": face.token]) == nil, "a pairing without an id or a real token is none")
        check(service.settings.token == "secret", "an iPhone's pairing leaves the watch's alone")

        // The same iPhone pairing again replaces its entry; another one is added.
        let second = Pairing.newToken()
        _ = ask("POST", "/v1/phone/pair", body: ["id": "phone-1", "name": "Pocket", "token": second])
        phones.answer(true)
        check(phones.all.count == 1 && ask("GET", "/v1/phone/face", token: token).status == 401 && ask("GET", "/v1/phone/face", token: second).status == 200, "pairing again replaces the old token")
        _ = ask("POST", "/v1/phone/pair", body: ["id": "phone-2", "name": "", "token": token])
        phones.answer(true)
        check(phones.all.map(\.name) == ["Pocket", "An iPhone"], "a second iPhone is another entry, with a name of some kind")

        check(ask("POST", "/v1/phone/unpair", token: second).status == 200 && phones.all.map(\.id) == ["phone-2"], "an iPhone can leave")
        phones.remove("phone-2")
        check(phones.all.isEmpty && ask("GET", "/v1/phone/face", token: token).status == 401, "and the Mac can remove one")
        check(ask("GET", "/v1/phone/nothing", token: token).status == 404, "other addresses are not there")

        let restored = PhoneAccess()
        restored.restore([PhoneAccess.Phone(id: "kept", name: "Kept", token: token, since: Date())])
        check(restored.handle(request("GET", "/v1/phone/face", token: token)).status == 200, "phones kept between launches are still let in")
    }

    // MARK: - Over a socket

    static func server() async throws {
        let service = MacService()
        service.settings.token = "secret"
        let first = MacServer(service: service)
        guard let port = await listen(first, preferred: 0) else { return check(false, "the server finds a port") }
        // The usual port is taken (by the first server): the second takes another.
        let second = MacServer(service: service)
        guard let other = await listen(second, preferred: port) else { return check(false, "a taken port falls back to a free one") }
        check(other != port && other != 0, "a taken port falls back to a free one: \(port), \(other)")
        first.stop()

        var answer = try await fetch(port: other, "POST", "/v1/run", token: "wrong", body: ["command": "echo hi", "write": false])
        check(answer.status == 401 && answer.json["error"] != nil, "the wrong token gets 401 over the wire")
        answer = try await fetch(port: other, "POST", "/v1/run", token: "secret", body: ["command": "echo hi | tr a-z A-Z", "write": false])
        check(answer.status == 200 && answer.json["status"] as? String == "done" && answer.json["output"] as? String == "HI\n", "a read runs over the wire: \(answer)")

        // The sandbox has no network: the same request that just worked fails from inside it.
        let curl = "curl -s -m 5 -o /dev/null -w '%{http_code}' http://127.0.0.1:\(other)/v1/run"
        let outside = CommandRunner.run(curl, profile: nil, timeLimit: 20)
        check(outside == .init(exit: 0, output: "401"), "curl reaches the server from outside the sandbox: \(outside)")
        let inside = CommandRunner.run(curl, profile: CommandRunner.readOnlyProfile(), timeLimit: 20)
        check(inside.exit != 0 && inside.output != "401", "and is stopped inside it: \(inside)")

        // An iPhone's calls, as the app makes them, with the Mac's user saying yes after a moment.
        let address = "127.0.0.1:\(other)"
        let token = Pairing.newToken()
        let face = SharedFace(id: "a1b2c3d4e5f6", name: "LensFace", address: "10.0.0.7", token: Pairing.newToken(), mac: "Test Mac", at: 5)
        service.phones.face = face
        service.phones.macName = "Test Mac"
        do {
            _ = try await MacClient.face(address, token: token)
            check(false, "an unpaired iPhone must be refused")
        } catch let failure as MacFailure {
            check(failure.status == 401, "an unpaired iPhone is refused with 401 over the wire")
        }
        let asked = try await MacClient.askToPair(address, phoneID: "phone-1", name: "Pocket", token: token)
        check(asked.code == Pairing.code(forToken: token) && asked.mac == "Test Mac", "the Mac answers with the code the iPhone works out")
        let waiting = try await MacClient.pairingState(address, token: token)
        check(waiting == "waiting", "the iPhone waits")
        service.phones.answer(true)
        let paired = try await MacClient.pairingState(address, token: token)
        let handed = try await MacClient.face(address, token: token)
        check(paired == "paired" && handed.mac == "Test Mac" && handed.face == face, "once let in, it is handed the watch")
        try await MacClient.unpair(address, token: token)
        check(service.phones.all.isEmpty, "and can leave again")
        answer = try await fetch(port: other, "POST", "/v1/run", token: token, body: ["command": "echo hi", "write": false])
        check(answer.status == 401, "an iPhone's token runs nothing on the Mac")

        answer = try await fetch(port: other, "POST", "/v1/run", token: "secret", body: ["command": "echo approved", "write": true, "reason": "check", "source": "chat"])
        guard answer.json["status"] as? String == "pending", let id = answer.json["id"] as? String else { return check(false, "a write waits: \(answer)") }
        Task.detached {
            try? await Task.sleep(nanoseconds: 500_000_000)
            service.approve(id)
        }
        let started = Date()
        answer = try await fetch(port: other, "GET", "/v1/run?id=\(id)&wait=25", token: "secret")
        check(answer.json["status"] as? String == "done" && answer.json["output"] as? String == "approved\n" && Date().timeIntervalSince(started) > 0.4, "the connection is held until the approved command has run: \(answer)")

        // A request that arrives in pieces, and one that is not HTTP.
        let body = #"{"command":"echo pieces","write":false}"#
        let pieces = ["POST /v1/run HTTP/1.1\r\nAuthorization: Bearer sec", "ret\r\nContent-Length: \(body.utf8.count)\r\n\r\n{\"comm", String(body.dropFirst(6))]
        let reply = raw(port: other, pieces)
        check(reply.hasPrefix("HTTP/1.1 200 OK\r\n") && reply.contains("Connection: close") && reply.contains("pieces\\n"), "a request in pieces is put together: \(reply)")
        check(raw(port: other, ["nonsense\r\n\r\n"]).hasPrefix("HTTP/1.1 400 "), "nonsense gets 400")
        second.stop()
    }

    /// Sends text over a plain socket, a piece at a time, and returns everything that comes back.
    static func raw(port: UInt16, _ pieces: [String]) -> String {
        let socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        defer { close(socket) }
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = port.bigEndian
        inet_pton(AF_INET, "127.0.0.1", &address.sin_addr)
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(socket, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        guard connected == 0 else { return "" }
        for piece in pieces {
            _ = piece.withCString { write(socket, $0, strlen($0)) }
            usleep(100_000)
        }
        var received: [UInt8] = []
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            let count = read(socket, &chunk, chunk.count)
            guard count > 0 else { break }
            received += chunk[..<count]
        }
        return String(decoding: received, as: UTF8.self)
    }

    // MARK: - Against a pretend watch

    static func drive(watch address: String, serveFor: Double?) async throws {
        let client = WatchClient.shared
        let state = try await client.state(address)
        print("state: id \(state.id ?? "-"), \(state.name ?? "-"), version \(state.version ?? "-"), Wi-Fi \(state.network ?? "-"), key \(state.hasKey == true), paired \(state.macPaired == true)")
        check(state.id != nil, "the watch says who it is")

        let service = MacService()
        let server = MacServer(service: service)
        guard let port = await listen(server, preferred: MacServer.preferredPort) else { return check(false, "the server listens") }
        print("listening on port \(port)")

        do {
            _ = try await client.chats(address, token: "not-the-token")
            check(false, "the watch must refuse an unpaired Mac")
        } catch let failure as WatchFailure {
            check(failure.status == 401, "an unpaired Mac is refused with 401")
            print("before pairing: \(failure.message)")
        }

        let token = Pairing.newToken()
        try await PairingFlow.pair(address: address, macName: PairingFlow.macName, port: port, token: token) { code in
            print("pairing: check that the watch shows \(code), then press its right button")
        }
        service.settings.token = token
        print("paired")
        try await client.hello(address, token: token, name: PairingFlow.macName, host: Pairing.localAddress(toward: address) ?? "127.0.0.1", port: port)
        let after = try await client.state(address)
        check(after.macPaired == true, "the watch says it is paired")

        // Calls made together still reach the watch one after another.
        async let one = client.chats(address, token: token)
        async let two = client.skills(address, token: token)
        async let three = client.scripts(address, token: token)
        let (chats, skills, scripts) = try await (one, two, three)
        print("chats: \(chats.map { "\($0.id) “\($0.title)” \($0.turns) turns" })")
        print("skills: \(skills.map { $0.name + ($0.builtin ? " (built in)" : "") })")
        print("scripts: \(scripts.scripts.map(\.name)), running \(scripts.running ?? "nothing")")
        check(!chats.isEmpty && chats.map(\.at) == chats.map(\.at).sorted(by: >), "chats come newest first")
        let turns = try await client.chat(address, token: token, id: chats[0].id)
        check(turns.count == chats[0].turns, "a chat has the turns its summary counts")

        try await client.save(Skill(name: "check-skill", description: "made by the checks", instructions: "Say hello & goodbye."), on: address, token: token)
        let skill = try await client.skill(address, token: token, name: "check-skill")
        check(skill.instructions == "Say hello & goodbye." && !skill.builtin, "a saved skill reads back")
        if let builtin = skills.first(where: \.builtin) {
            do {
                try await client.removeSkill(address, token: token, name: builtin.name)
                check(false, "a built-in skill must not be removable")
            } catch let failure as WatchFailure {
                print("removing a built-in skill: \(failure.message)")
            }
        }
        try await client.removeSkill(address, token: token, name: "check-skill")
        let remaining = try await client.skills(address, token: token)
        check(!remaining.contains { $0.name == "check-skill" }, "a removed skill is gone")

        do {
            try await client.save(Script(name: "check-script", description: "broken", code: "loop {\n  beep();\n"), on: address, token: token)
            check(false, "a script that does not compile must be refused")
        } catch let failure as WatchFailure {
            check(failure.status == 400, "a compile error is a 400")
            print("saving a broken script: \(failure.message)")
        }
        try await client.save(Script(name: "check-script", description: "fine", code: "loop { beep(); }"), on: address, token: token)
        let blink = try await client.scriptIcon(address, token: token, name: "blink")
        check(blink.starts(with: [0x89, 0x50, 0x4E, 0x47]), "a script's icon is a PNG")
        let saved = try await client.scripts(address, token: token)
        check(saved.icons.drawing.contains("check-script") && saved.scripts.first { $0.name == "check-script" }?.icon == 0, "a new script waits for its icon")
        try await client.drawScriptIcon(address, token: token, name: "check-script", idea: "a bell")
        do {
            _ = try await client.scriptIcon(address, token: token, name: "check-script")
            check(false, "an icon that is not drawn yet must be missing")
        } catch let failure as WatchFailure {
            check(failure.status == 404, "a script without an icon answers 404")
        }
        try await client.runScript(address, token: token, name: "check-script")
        let running = try await client.scripts(address, token: token)
        check(running.running == "check-script", "the script runs")
        try await client.stopScript(address, token: token)
        try await client.removeScript(address, token: token, name: "check-script")
        let stopped = try await client.scripts(address, token: token)
        check(stopped.running == nil && !stopped.scripts.contains { $0.name == "check-script" }, "and is stopped and removed")

        // The screen, the log, a typed question and firmware over Wi-Fi: only on firmware that has them.
        do {
            let first = try ScreenFrame.decode(try await client.screen(address, token: token))
            check(first.width == 466 && first.height == 466, "the screen is 466 on a side")
            let log = try await client.log(address, token: token)
            print("screen: \(first.width)x\(first.height); log: \(log.split(separator: "\n").count) lines")
            let before = try await client.chats(address, token: token).reduce(0) { $0 + $1.turns }
            try await client.ask(address, token: token, text: "a question typed on the Mac")
            do {
                try await client.ask(address, token: token, text: "another at once")
                check(false, "a busy watch must refuse a second question")
            } catch let failure as WatchFailure {
                check(failure.status == 409, "a busy watch refuses with 409")
            }
            try await Task.sleep(nanoseconds: 2_500_000_000)
            let grown = try await client.chats(address, token: token)
            check(grown.reduce(0) { $0 + $1.turns } == before + 1, "the question becomes a turn")
            let asked = try await client.chat(address, token: token, id: grown[0].id)
            check(asked.last?.q == "a question typed on the Mac" && asked.last?.a.isEmpty == false, "with its answer")

            // Firmware over Wi-Fi: the image is sent whole, and the watch then runs it.
            let image = Data([0xE9]) + Data(repeating: 0x5A, count: 300_000)
            let sent = Counter()
            try await client.installFirmware(address, token: token, image: image) { fraction in
                if fraction >= 1 { sent.add() }
            }
            check(sent.value >= 1, "the upload reports its progress to the end")
            let updated = try await client.state(address)
            check(updated.version != nil && updated.version != state.version, "the watch runs the new firmware")
            print("firmware: \(state.version ?? "-") became \(updated.version ?? "-")")
            do {
                try await client.installFirmware(address, token: "not-the-token", image: image) { _ in }
                check(false, "firmware needs the token")
            } catch let failure as WatchFailure {
                check(failure.status == 401, "firmware is refused without the token")
            }
            do {
                try await client.installFirmware(address, token: token, image: Data(repeating: 0, count: 4096)) { _ in }
                check(false, "a file that is no image must not be sent")
            } catch let failure as WatchFailure {
                check(failure.status == nil, "a file that is no image is refused before it is sent")
            }
            // A touch and a press from afar; a press of the left button puts the pretend watch to sleep.
            try await client.touch(address, token: token, path: [(x: 100, y: 233, ms: 0), (x: 300, y: 233, ms: 180)])
            try await client.press(address, token: token, button: .left)
            let slept = try await client.state(address)
            check(slept.asleep == true, "a press of the left button puts it to sleep")
            try await client.press(address, token: token, button: .right)
            let woken = try await client.state(address)
            check(woken.asleep == false, "and a press of any button wakes it")
            try await client.sleep(address, true)
            try await client.sleep(address, false)
            do {
                try await client.press(address, token: "not-the-token", button: .right)
                check(false, "a press needs the token")
            } catch let failure as WatchFailure {
                check(failure.status == 401, "a press is refused without the token")
            }
            do {
                _ = try await client.screen(address, token: "not-the-token")
                check(false, "the screen needs the token")
            } catch let failure as WatchFailure {
                check(failure.status == 401, "the screen is refused without the token")
            }
        } catch let failure as WatchFailure where failure.status == 404 {
            print("this firmware has no screen, log or ask: \(failure.message)")
        }
        print("watch API checks passed")

        guard let serveFor else {
            try await client.unpair(address, token: token)
            print("unpaired")
            return
        }
        service.onPending = { record in
            print("asked: \(record.write ? "write" : "read") from \(record.source): \(record.command) (\(record.reason))")
            DispatchQueue.global().asyncAfter(deadline: .now() + 1) {
                if record.command.contains("deny-me") { service.deny(record.id) } else { service.approve(record.id) }
            }
        }
        service.requests.onChange = {
            if let last = service.requests.all().last, last.isSettled { print("\(last.state.rawValue): \(last.command)") }
        }
        print("serving for \(Int(serveFor)) seconds; try: python3 Tests/fake-watch.py --run \"ls ~\"")
        try await Task.sleep(nanoseconds: UInt64(serveFor * 1_000_000_000))
        // The pretend watch may have been stopped by now; that is not a failure.
        do {
            try await client.unpair(address, token: token)
            print("unpaired")
        } catch {
            print("not unpaired: \(error.localizedDescription)")
        }
    }
}

/// Counts calls made from any thread.
final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func add() { lock.lock(); count += 1; lock.unlock() }
    var value: Int { lock.lock(); defer { lock.unlock() }; return count }
}
