import Foundation

/// Runs the shell commands the watch's agent asks for. A read-only command runs inside a
/// sandbox that cannot write, use the network, script other apps or open anything; a command
/// the user approved runs as the user would run it in a terminal.
enum CommandRunner {
    static let searchPath = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    static let readOnlyTimeLimit: TimeInterval = 20
    static let approvedTimeLimit: TimeInterval = 120
    /// The watch has little memory, and the agent little context: only the end of long output is sent.
    static let outputLimit = 6000

    struct Result: Equatable {
        var exit: Int32
        var output: String
        var timedOut = false
    }

    /// The sandbox profile for read-only commands. Besides refusing writes and the network, it
    /// hides the places secrets are kept, and any folders the user added.
    static func readOnlyProfile(home: String = NSHomeDirectory(), unreadable: [String] = []) -> String {
        func quoted(_ path: String) -> String {
            "\"" + path.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"") + "\""
        }
        // The sandbox sees paths with their links followed, so both spellings are named.
        func spellings(_ path: String) -> [String] {
            let plain = (path as NSString).standardizingPath
            let followed = realPath(plain)
            return plain == followed ? [plain] : [plain, followed]
        }
        var hidden: [String] = []
        for home in spellings(home) {
            for folder in [".ssh", ".aws", ".gnupg", "Library/Keychains", ".config/gh", "Library/Cookies"] {
                hidden.append("(subpath \(quoted(home + "/" + folder)))")
            }
            hidden.append("(literal \(quoted(home + "/.netrc")))")
        }
        for folder in unreadable {
            let trimmed = folder.trimmingCharacters(in: .whitespaces)
            guard !trimmed.isEmpty else { continue }
            let full = trimmed == "~" ? home : trimmed.hasPrefix("~/") ? home + trimmed.dropFirst(1) : trimmed
            guard full.hasPrefix("/") else { continue }
            for path in spellings(full) { hidden.append("(subpath \(quoted(path)))") }
        }
        return "(version 1)(allow default)(deny file-write*)"
            + "(allow file-write* (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))"
            + "(deny network*)(deny appleevent-send)(deny lsopen)"
            + "(deny file-read* \(hidden.joined(separator: " ")))"
    }

    /// The path with every link followed, as the sandbox sees it (Foundation's own resolving
    /// leaves /private off, which the sandbox does not). A part that does not exist yet is kept as written.
    static func realPath(_ path: String) -> String {
        if let real = realpath(path, nil) {
            defer { free(real) }
            return String(cString: real)
        }
        let parent = (path as NSString).deletingLastPathComponent
        guard parent != path, !parent.isEmpty else { return path }
        return (realPath(parent) as NSString).appendingPathComponent((path as NSString).lastPathComponent)
    }

    /// Runs `command` with zsh and waits for it. With a profile it runs inside that sandbox.
    /// The command gets its own process group, so when its time is up everything it started is
    /// stopped with it, and a pipeline cannot linger.
    static func run(_ command: String, profile: String?, timeLimit: TimeInterval, home: String = NSHomeDirectory(), grace: TimeInterval = 2) -> Result {
        // The command starts in the home folder, as a new terminal window does.
        let script = "cd -- \"$HOME\"\n" + command
        let arguments = profile.map { ["/usr/bin/sandbox-exec", "-p", $0, "/bin/zsh", "-c", script] } ?? ["/bin/zsh", "-c", script]
        var environment = ProcessInfo.processInfo.environment
        environment["PATH"] = searchPath
        environment["HOME"] = home

        var ends: [Int32] = [0, 0]
        guard pipe(&ends) == 0 else { return Result(exit: 127, output: "Could not start the command: no pipe.") }
        let (output, input) = (ends[0], ends[1])
        defer { close(output) }

        var actions: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&actions)
        defer { posix_spawn_file_actions_destroy(&actions) }
        posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        posix_spawn_file_actions_adddup2(&actions, input, 1)
        posix_spawn_file_actions_adddup2(&actions, input, 2)
        var attributes: posix_spawnattr_t?
        posix_spawnattr_init(&attributes)
        defer { posix_spawnattr_destroy(&attributes) }
        // Its own group, and none of the app's open files.
        posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT))
        posix_spawnattr_setpgroup(&attributes, 0)

        var argv: [UnsafeMutablePointer<CChar>?] = arguments.map { strdup($0) } + [nil]
        var envp: [UnsafeMutablePointer<CChar>?] = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer { (argv + envp).forEach { free($0) } }
        var child: pid_t = 0
        let spawned = posix_spawn(&child, arguments[0], &actions, &attributes, &argv, &envp)
        close(input)
        guard spawned == 0 else {
            return Result(exit: 127, output: "Could not start the command: \(String(cString: strerror(spawned))).")
        }

        _ = fcntl(output, F_SETFL, fcntl(output, F_GETFL) | O_NONBLOCK)
        var collected: [UInt8] = []
        var chunk = [UInt8](repeating: 0, count: 16 * 1024)
        var ended = false
        /// Reads what is waiting. Only the end is wanted, so the start of very long output is let go.
        func drain() {
            while !ended {
                let count = read(output, &chunk, chunk.count)
                if count > 0 {
                    collected += chunk[..<count]
                    if collected.count > 1 << 20 { collected.removeFirst(collected.count - (1 << 19)) }
                } else {
                    if count == 0 { ended = true }
                    return
                }
            }
        }

        let deadline = Date().addingTimeInterval(timeLimit)
        var killAt: Date?
        var status: Int32 = 0
        var timedOut = false
        while true {
            var waiting = pollfd(fd: output, events: Int16(POLLIN), revents: 0)
            if ended { usleep(5000) } else { _ = poll(&waiting, 1, 50) }
            drain()
            if waitpid(child, &status, WNOHANG) == child { break }
            let now = Date()
            if let kill = killAt {
                if now >= kill { Darwin.kill(-child, SIGKILL) }
            } else if now >= deadline {
                timedOut = true
                Darwin.kill(-child, SIGTERM)
                killAt = now.addingTimeInterval(grace)
            }
        }
        // What the command wrote last may still be in the pipe. Something it left running in the
        // background can hold the pipe open, so this does not wait for the end for long.
        let patience = Date().addingTimeInterval(0.3)
        while !ended, Date() < patience {
            var waiting = pollfd(fd: output, events: Int16(POLLIN), revents: 0)
            _ = poll(&waiting, 1, 20)
            drain()
        }

        let signalled = status & 0x7f
        let exit = signalled == 0 ? (status >> 8) & 0xff : 128 + signalled
        var text = cut(String(decoding: collected, as: UTF8.self))
        if timedOut {
            if !text.isEmpty, !text.hasSuffix("\n") { text += "\n" }
            text += "[Stopped: the command ran longer than the \(Int(timeLimit)) seconds it is allowed.]"
        }
        return Result(exit: exit, output: text, timedOut: timedOut)
    }

    /// The last `limit` characters, with a note when the start was left out.
    static func cut(_ output: String, limit: Int = outputLimit) -> String {
        guard output.count > limit else { return output }
        return "[Output cut: these are the last \(limit) of \(output.count) characters.]\n" + String(output.suffix(limit))
    }
}
