import Foundation

/// The small shared rules of pairing: the token, the code both sides show, and how this Mac
/// finds the address the watch can reach it at.
enum Pairing {
    static let keychainService = "com.syousif.LensFlash.pairing"

    /// 32 random bytes as hex. The watch sends it back as a Bearer token on every request.
    static func newToken() -> String {
        var generator = SystemRandomNumberGenerator()
        return (0..<32).map { _ in String(format: "%02x", UInt8.random(in: 0...255, using: &generator)) }.joined()
    }

    /// Whether `text` could be a token: 32 to 128 letters and digits, which is the watch's rule too.
    static func isToken(_ text: String) -> Bool {
        (32...128).contains(text.utf8.count) && text.utf8.allSatisfy { ($0 >= 48 && $0 <= 57) || ($0 >= 65 && $0 <= 90) || ($0 >= 97 && $0 <= 122) }
    }

    /// The four digits shown on the watch and in the app, so the user can see both ends hold the
    /// same token: FNV-1a (32 bit) of the token's bytes, modulo 10000.
    static func code(forToken token: String) -> String {
        var hash: UInt32 = 0x811c_9dc5
        for byte in token.utf8 {
            hash ^= UInt32(byte)
            hash = hash &* 0x0100_0193
        }
        return String(format: "%04d", hash % 10000)
    }

    /// Compares without stopping at the first difference, so timing does not give a token away.
    static func sameToken(_ a: String, _ b: String) -> Bool {
        let left = Array(a.utf8), right = Array(b.utf8)
        guard left.count == right.count else { return false }
        var difference: UInt8 = 0
        for index in left.indices { difference |= left[index] ^ right[index] }
        return difference == 0
    }

    /// "192.168.1.20" from "192.168.1.20:8099"; the host is returned as it is without a port.
    static func split(address: String) -> (host: String, port: Int?) {
        let trimmed = address.trimmingCharacters(in: .whitespaces)
        guard let colon = trimmed.lastIndex(of: ":"), let port = Int(trimmed[trimmed.index(after: colon)...]), (1...65535).contains(port) else {
            return (trimmed, nil)
        }
        return (String(trimmed[..<colon]), port)
    }

    /// This Mac's IPv4 address on the route to the watch. A UDP socket "connected" to the watch
    /// sends nothing, but makes the system pick the local address it would send from.
    static func localAddress(toward watch: String) -> String? {
        var remote = sockaddr_in()
        remote.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        remote.sin_family = sa_family_t(AF_INET)
        remote.sin_port = UInt16(9).bigEndian
        guard inet_pton(AF_INET, split(address: watch).host, &remote.sin_addr) == 1 else { return anyLocalAddress() }
        let socket = Darwin.socket(AF_INET, SOCK_DGRAM, 0)
        guard socket >= 0 else { return anyLocalAddress() }
        defer { close(socket) }
        let connected = withUnsafePointer(to: &remote) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(socket, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        guard connected == 0 else { return anyLocalAddress() }
        var local = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let named = withUnsafeMutablePointer(to: &local) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(socket, $0, &length) }
        }
        guard named == 0 else { return anyLocalAddress() }
        return text(of: local.sin_addr)
    }

    /// The first IPv4 address of a running interface that is not the loopback; used when the
    /// watch was given by name, so there is no address to route toward.
    private static func anyLocalAddress() -> String? {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0 else { return nil }
        defer { freeifaddrs(list) }
        var next = list
        while let entry = next {
            next = entry.pointee.ifa_next
            let flags = Int32(entry.pointee.ifa_flags)
            guard flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0, let address = entry.pointee.ifa_addr,
                  address.pointee.sa_family == sa_family_t(AF_INET) else { continue }
            return address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { text(of: $0.pointee.sin_addr) }
        }
        return nil
    }

    private static func text(of address: in_addr) -> String? {
        var address = address
        var buffer = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
        guard inet_ntop(AF_INET, &address, &buffer, socklen_t(buffer.count)) != nil else { return nil }
        return String(cString: buffer)
    }
}
