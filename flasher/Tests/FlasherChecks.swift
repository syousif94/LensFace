import CryptoKit
import Foundation

// Flashes an image into a pretend ESP32-S3: a pseudo-terminal whose other end answers the ROM
// bootloader protocol the way the chip does.
//
//   xcrun swiftc -parse-as-library Sources/ESP32S3Flasher.swift Sources/FirmwareReleases.swift Tests/FlasherChecks.swift -o /tmp/lensed-flasher-checks
//   /tmp/lensed-flasher-checks [lensed-face-full.bin]

final class FakeESP32S3: @unchecked Sendable {
    let path: String
    private let master: Int32
    var flash = [UInt8](repeating: 0xAA, count: 16 << 20)
    var chipID: UInt32 = 9
    var flashSize: UInt32 = 0
    private var beginOffset = 0
    private(set) var blocksWritten = 0
    private(set) var registersWritten: [UInt32: UInt32] = [:]

    init() {
        var master: Int32 = 0, slave: Int32 = 0
        var name = [CChar](repeating: 0, count: 1024)
        precondition(openpty(&master, &slave, &name, nil, nil) == 0)
        self.master = master
        path = String(cString: name)
        // The slave stays open so the name remains valid between flasher opens.
        Thread.detachNewThread { [self] in serve() }
    }

    private func serve() {
        var buffer: [UInt8] = []
        var chunk = [UInt8](repeating: 0, count: 8192)
        while true {
            let count = read(master, &chunk, chunk.count)
            guard count > 0 else { return }
            buffer += chunk[..<count]
            while let frame = ESP32S3Flasher.slipDecode(&buffer) { handle(frame) }
        }
    }

    private func reply(_ opcode: UInt8, value: UInt32 = 0, data: [UInt8] = [], error: UInt8 = 0) {
        let body = data + [error == 0 ? 0 : 1, error, 0, 0]
        let frame = ESP32S3Flasher.slipEncode([0x01, opcode, UInt8(body.count), 0] + ESP32S3Flasher.le32(value) + body)
        _ = frame.withUnsafeBytes { write(master, $0.baseAddress, $0.count) }
    }

    private func handle(_ frame: [UInt8]) {
        guard frame.count >= 8, frame[0] == 0x00 else { return }
        let opcode = frame[1]
        let checksum = frame[4]
        let data = Array(frame[8...])
        func word(_ index: Int) -> Int {
            Int(data[index * 4]) | Int(data[index * 4 + 1]) << 8 | Int(data[index * 4 + 2]) << 16 | Int(data[index * 4 + 3]) << 24
        }
        switch opcode {
        case 0x08: for _ in 0..<3 { reply(opcode) }
        case 0x14: reply(opcode, data: [UInt8](repeating: 0, count: 12) + ESP32S3Flasher.le32(chipID) + ESP32S3Flasher.le32(0))
        // the port in use: the chip's own USB
        case 0x0A: reply(opcode, value: UInt32(word(0)) == 0x3FCE_F14C ? 4 : 0)
        case 0x09:
            registersWritten[UInt32(word(0))] = UInt32(word(1))
            reply(opcode)
        case 0x0D: reply(opcode)
        case 0x0B:
            flashSize = UInt32(word(1))
            reply(opcode)
        case 0x02:
            // this ROM takes a fifth word, for encrypted writes
            guard data.count == 20, word(4) == 0 else { return reply(opcode, error: 0x05) }
            beginOffset = word(3)
            flash.replaceSubrange(beginOffset..<beginOffset + word(0), with: [UInt8](repeating: 0xFF, count: word(0)))
            reply(opcode)
        case 0x03:
            let payload = Array(data[16...])
            guard payload.count == word(0), payload.reduce(0xEF, ^) == checksum else { return reply(opcode, error: 0x07) }
            let at = beginOffset + word(1) * payload.count
            flash.replaceSubrange(at..<at + payload.count, with: payload)
            blocksWritten += 1
            reply(opcode)
        case 0x13:
            let digest = Insecure.MD5.hash(data: Data(flash[word(0)..<word(0) + word(1)]))
            reply(opcode, data: Array(digest.map { String(format: "%02x", $0) }.joined().utf8))
        default: reply(opcode, error: 0xFF)
        }
    }
}

func check(_ condition: @autoclosure () -> Bool, _ message: String, line: Int = #line) {
    guard condition() else {
        print("FAILED (line \(line)): \(message)")
        exit(1)
    }
}

/// One partition table entry.
func entry(_ name: String, type: UInt8, subtype: UInt8, offset: UInt32, size: UInt32) -> [UInt8] {
    [0xAA, 0x50, type, subtype] + ESP32S3Flasher.le32(offset) + ESP32S3Flasher.le32(size)
        + Array(name.utf8) + [UInt8](repeating: 0, count: 16 - name.utf8.count) + [0, 0, 0, 0]
}

@main
struct FlasherChecks {
    static func main() throws {
        // SLIP framing escapes the delimiter and the escape byte.
        let raw: [UInt8] = [0x01, 0xC0, 0xDB, 0x02]
        var encoded = ESP32S3Flasher.slipEncode(raw)
        check(encoded == [0xC0, 0x01, 0xDB, 0xDC, 0xDB, 0xDD, 0x02, 0xC0], "SLIP encoding")
        var partial = Array(encoded.dropLast(2))
        check(ESP32S3Flasher.slipDecode(&partial) == nil && !partial.isEmpty, "a partial frame waits for its end")
        encoded += ESP32S3Flasher.slipEncode([0x05])
        check(ESP32S3Flasher.slipDecode(&encoded) == raw, "SLIP decoding")
        check(ESP32S3Flasher.slipDecode(&encoded) == [0x05], "the next frame follows")

        // GitHub's release list: firmware releases with the whole-flash image, newest first.
        let base = "https://github.com/syousif94/lensed-face/releases/download"
        let listing = """
        [{"tag_name":"v0.2.0","draft":false,"prerelease":false,"published_at":"2026-12-28T22:00:00Z","assets":[
            {"name":"lensed-face-fw.bin","size":2188896,"browser_download_url":"\(base)/v0.2.0/lensed-face-fw.bin"},
            {"name":"lensed-face-full.bin","size":2319968,"browser_download_url":"\(base)/v0.2.0/lensed-face-full.bin"}]},
         {"tag_name":"v0.10.0","draft":false,"prerelease":false,"assets":[
            {"name":"lensed-face-full.bin","size":5,"browser_download_url":"\(base)/v0.10.0/lensed-face-full.bin"}]},
         {"tag_name":"v0.9.0","draft":true,"prerelease":false,"assets":[
            {"name":"lensed-face-full.bin","size":5,"browser_download_url":"\(base)/v0.9.0/lensed-face-full.bin"}]},
         {"tag_name":"v0.8.0","draft":false,"prerelease":false,"assets":[
            {"name":"lensed-face-full.bin","size":5,"browser_download_url":"https://example.com/lensed-face-full.bin"}]},
         {"tag_name":"v0.1.0","draft":false,"prerelease":false,"assets":[
            {"name":"lensed-face-fw.bin","size":5,"browser_download_url":"\(base)/v0.1.0/lensed-face-fw.bin"}]},
         {"tag_name":"flasher-v1.0-202612290000","draft":false,"prerelease":false,"assets":[
            {"name":"lensed-face-full.bin","size":5,"browser_download_url":"\(base)/flasher-v1.0-202612290000/lensed-face-full.bin"}]}]
        """
        let releases = FirmwareReleases.parse(Data(listing.utf8))
        check(releases.map(\.version) == ["0.10.0", "0.2.0"], "firmware releases, newest first, without drafts, other hosts, update-only or flasher releases")
        check(releases.last?.size == 2_319_968 && releases.last?.published != nil, "a release carries its size and date")
        check(FirmwareReleases.parse(Data("{\"message\":\"rate limited\"}".utf8)).isEmpty, "an error reply has no releases")

        // An image laid out like a merged one: bootloader, partition table, blank settings, app.
        var image = [UInt8](repeating: 0xFF, count: 0x24F37)
        func fill(_ range: Range<Int>) { for index in range { image[index] = UInt8(truncatingIfNeeded: index &* 31 &+ index >> 8) } }
        fill(0..<0x51B0)
        image.replaceSubrange(0..<4, with: [0xE9, 0x03, 0x02, 0x40])
        image.replaceSubrange(12..<14, with: [0x09, 0x00])
        let table = entry("nvs", type: 1, subtype: 2, offset: 0x9000, size: 0x6000) + entry("phy_init", type: 1, subtype: 1, offset: 0xF000, size: 0x1000)
            + entry("otadata", type: 1, subtype: 0, offset: 0x10000, size: 0x2000)
            + entry("ota_0", type: 0, subtype: 0x10, offset: 0x20000, size: 0x600000) + entry("ota_1", type: 0, subtype: 0x11, offset: 0x620000, size: 0x600000)
        image.replaceSubrange(0x8000..<0x8000 + table.count, with: table)
        fill(0x20000..<0x24F37)
        image[0x20000] = 0xE9
        // a blank sector inside the app
        image.replaceSubrange(0x22000..<0x23000, with: [UInt8](repeating: 0xFF, count: 0x1000))

        let plan = try ESP32S3Flasher.plan(forImage: image)
        check(plan.flashSize == 16 << 20, "flash size from the bootloader header")
        check(plan.segments.map(\.offset) == [0, 0x8000, 0x10000, 0x20000], "bootloader, partition table, slot record, app")
        check(plan.segments.map(\.data.count) == [0x6000, 0x1000, 0x2000, 0x5000], "segments are whole sectors, the app in one piece")
        check(plan.segments[2].data.allSatisfy { $0 == 0xFF }, "the slot record is erased")
        check((try? ESP32S3Flasher.plan(forImage: image, eraseSettings: true))?.segments.map(\.offset) == [0, 0x8000, 0x9000, 0x10000, 0x20000], "settings are erased on request")
        check((try? ESP32S3Flasher.plan(forImage: Array(image[0x20000...]))) == nil, "an app-only image is refused")
        var other = image
        other[12] = 0x00
        check((try? ESP32S3Flasher.plan(forImage: other)) == nil, "an image for another chip is refused")

        // A full flash against the pretend chip.
        let chip = FakeESP32S3()
        var stages: [ESP32S3Flasher.Stage] = []
        try ESP32S3Flasher.flash(image: image, port: chip.path) { stages.append($0) }
        check(chip.flashSize == 16 << 20, "the flash size is sent")
        check(Array(chip.flash[..<0x51B0]) == Array(image[..<0x51B0]), "bootloader written")
        check(Array(chip.flash[0x8000..<0x8000 + table.count]) == table, "partition table written")
        check(Array(chip.flash[0x20000..<0x24F37]) == Array(image[0x20000..<0x24F37]), "app written, its blank sector erased")
        check(chip.flash[0x9000..<0x10000].allSatisfy { $0 == 0xAA }, "saved settings are left alone")
        check(chip.flash[0x10000..<0x12000].allSatisfy { $0 == 0xFF }, "the slot record is erased")
        check(chip.flash[0x12000..<0x20000].allSatisfy { $0 == 0xAA } && chip.flash[0x25000...].allSatisfy { $0 == 0xAA }, "nothing outside the image is touched")
        check(chip.blocksWritten == (0x6000 + 0x1000 + 0x2000 + 0x5000) / 1024, "every block is written once")
        check(chip.registersWritten[0x6000_8098] == 0 && chip.registersWritten[0x6000_80B4] == 1 << 31, "the watchdogs are turned off over the chip's USB")
        check(stages.first == .connecting && stages.last == .restarting && stages.contains(.writing(1)) && stages.contains(.verifying), "progress runs from connecting to restarting")

        let wiped = FakeESP32S3()
        try ESP32S3Flasher.flash(image: image, port: wiped.path, eraseSettings: true) { _ in }
        check(wiped.flash[0x9000..<0xF000].allSatisfy { $0 == 0xFF } && wiped.flash[0xF000..<0x10000].allSatisfy { $0 == 0xAA }, "only the settings are erased on request")

        // Another chip is refused before anything is erased.
        let wrong = FakeESP32S3()
        wrong.chipID = 0
        do {
            try ESP32S3Flasher.flash(image: image, port: wrong.path) { _ in }
            check(false, "a different chip must be refused")
        } catch ESP32S3Flasher.Failure.wrongChip {
            check(wrong.flash.allSatisfy { $0 == 0xAA }, "a refused chip is not written")
        }

        // Nothing listening: reported as no bootloader.
        do {
            try ESP32S3Flasher.flash(image: image, port: "/dev/null") { _ in }
            check(false, "no chip must fail")
        } catch ESP32S3Flasher.Failure.noBootloader {}

        // A real image from `scripts/release.sh`, when one is given.
        if CommandLine.arguments.count > 1 {
            let real = [UInt8](try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
            let board = FakeESP32S3()
            try ESP32S3Flasher.flash(image: real, port: board.path) { _ in }
            check(Array(board.flash[0x20000..<real.count]) == Array(real[0x20000...]), "the real image's app is written")
            check(board.flash[0x9000..<0x10000].allSatisfy { $0 == 0xAA }, "the real image leaves settings alone")
            print("real image: \(real.count) bytes in \(board.blocksWritten) blocks")
        }

        print("Lensed Face flasher checks passed")
    }
}
