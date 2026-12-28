import CryptoKit
import Foundation

/// Writes a whole-flash firmware image to the face's ESP32-S3 over USB, speaking the chip's ROM
/// bootloader protocol (the one esptool uses) directly, so nothing else has to be installed.
///
/// Everything here blocks, so call it off the main thread.
enum ESP32S3Flasher {

    enum Failure: LocalizedError {
        case cannotOpen(String, Int32)
        case noBootloader
        case wrongChip(UInt32)
        case timeout(String)
        case rejected(String, UInt8)
        case verifyFailed(UInt32)
        case badImage(String)

        var errorDescription: String? {
            switch self {
            case .cannotOpen(let path, let code):
                "Could not open \(path): \(String(cString: strerror(code))). Close any serial monitor that is using it."
            case .noBootloader:
                "The face did not enter its bootloader. Unplug it, plug it back in with a data cable, and try again."
            case .wrongChip(let id):
                "This is not an ESP32-S3 (chip \(id)). The firmware only runs on the M5Stack StopWatch."
            case .timeout(let step): "The face stopped answering (\(step)). Check the cable and try again."
            case .rejected(let step, let code): "The face refused the command (\(step), error \(code))."
            case .verifyFailed(let offset): "The data read back at 0x\(String(offset, radix: 16)) does not match. Try again."
            case .badImage(let why): "This is not a Lensed Face firmware image: \(why)."
            }
        }
    }

    // MARK: - Ports

    /// USB serial devices now plugged in, as `/dev/cu.*` paths. The StopWatch shows up as `usbmodem`.
    static func serialPorts() -> [String] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: "/dev")) ?? []
        return names.filter { name in
            name.hasPrefix("cu.") && ["usbmodem", "usbserial", "SLAB_USBtoUART", "wchusbserial"].contains { name.contains($0) }
        }.sorted().map { "/dev/" + $0 }
    }

    // MARK: - Image

    /// A run of bytes to write at `offset`.
    struct Segment: Equatable {
        var offset: UInt32
        var data: [UInt8]
    }

    struct Partition: Equatable {
        var name: String
        var type: UInt8
        var subtype: UInt8
        var offset: Int
        var size: Int

        var isApp: Bool { type == 0 }
    }

    /// What to write for one image.
    struct Plan: Equatable {
        var flashSize: UInt32
        var segments: [Segment]
    }

    static let sectorSize = 4096
    static let blockSize = 1024
    static let partitionTableOffset = 0x8000
    static let chipID: UInt32 = 9

    static func le32(_ value: UInt32) -> [UInt8] {
        [UInt8(value & 0xFF), UInt8(value >> 8 & 0xFF), UInt8(value >> 16 & 0xFF), UInt8(value >> 24)]
    }

    private static func word(_ bytes: [UInt8], _ at: Int) -> Int {
        Int(bytes[at]) | Int(bytes[at + 1]) << 8 | Int(bytes[at + 2]) << 16 | Int(bytes[at + 3]) << 24
    }

    /// The partition table of a whole-flash image.
    static func partitions(ofImage image: [UInt8]) -> [Partition] {
        var found: [Partition] = []
        var at = partitionTableOffset
        while at + 32 <= image.count, image[at] == 0xAA, image[at + 1] == 0x50 {
            let name = String(decoding: image[(at + 12)..<(at + 28)].prefix { $0 != 0 }, as: UTF8.self)
            found.append(Partition(name: name, type: image[at + 2], subtype: image[at + 3], offset: word(image, at + 4), size: word(image, at + 8)))
            at += 32
        }
        return found
    }

    /// Checks that `image` is a whole-flash ESP32-S3 image (bootloader at 0, partition table at
    /// 0x8000, as `espflash save-image --merge` writes) and lays out what to write.
    ///
    /// Blank (all 0xFF) sectors before the app are left out, so they are neither erased nor
    /// written and the face's saved settings survive. Two areas are erased on top of the image:
    /// the record of which app slot to start, so the face starts the firmware just written and
    /// not one a Wi-Fi update left in the other slot, and with `eraseSettings` the settings.
    static func plan(forImage image: [UInt8], eraseSettings: Bool = false) throws -> Plan {
        guard image.count > partitionTableOffset + 32 else { throw Failure.badImage("the file is too small") }
        guard image[0] == 0xE9 else { throw Failure.badImage("it has no bootloader at the start") }
        guard word(image, 12) & 0xFFFF == Int(chipID) else { throw Failure.badImage("it was built for another chip") }
        let megabytes: [UInt8: UInt32] = [0: 1, 1: 2, 2: 4, 3: 8, 4: 16, 5: 32]
        guard let size = megabytes[image[3] >> 4] else { throw Failure.badImage("its flash size is unknown") }
        let flashSize = Int(size) << 20
        guard image.count <= flashSize else { throw Failure.badImage("it is larger than the flash") }

        let table = partitions(ofImage: image)
        guard !table.isEmpty else {
            throw Failure.badImage("it has no partition table (use lensed-face-full.bin, not the update file lensed-face-fw.bin)")
        }
        guard table.allSatisfy({ $0.offset >= 0 && $0.size > 0 && $0.offset + $0.size <= flashSize }) else {
            throw Failure.badImage("its partition table does not fit the flash")
        }
        guard let app = table.filter(\.isApp).map(\.offset).min(), app % sectorSize == 0, app < image.count, image[app] == 0xE9 else {
            throw Failure.badImage("it has no app")
        }

        func padded(_ bytes: ArraySlice<UInt8>) -> [UInt8] {
            Array(bytes) + [UInt8](repeating: 0xFF, count: (blockSize - bytes.count % blockSize) % blockSize)
        }
        var segments: [Segment] = []
        var start: Int?
        for sector in 0...(app / sectorSize) {
            let lower = sector * sectorSize
            let blank = lower == app || image[lower..<lower + sectorSize].allSatisfy { $0 == 0xFF }
            if !blank, start == nil { start = lower }
            if blank, let from = start {
                segments.append(Segment(offset: UInt32(from), data: padded(image[from..<lower])))
                start = nil
            }
        }
        // The app goes in whole: a blank sector inside it still has to be erased.
        segments.append(Segment(offset: UInt32(app), data: padded(image[app...])))

        for partition in table where partition.type == 1 && (partition.subtype == 0 || (eraseSettings && partition.subtype == 2)) {
            let range = partition.offset..<(partition.offset + partition.size)
            guard !segments.contains(where: { range.overlaps(Int($0.offset)..<(Int($0.offset) + $0.data.count)) }) else { continue }
            segments.append(Segment(offset: UInt32(partition.offset), data: [UInt8](repeating: 0xFF, count: partition.size)))
        }
        return Plan(flashSize: UInt32(flashSize), segments: segments.sorted { $0.offset < $1.offset })
    }

    // MARK: - Flashing

    enum Stage: Equatable {
        case connecting
        case erasing
        /// Fraction written, 0...1.
        case writing(Double)
        case verifying
        case restarting
    }

    /// Puts the face in its bootloader, writes `image`, checks it and restarts the face into the
    /// new firmware.
    static func flash(image: [UInt8], port path: String, eraseSettings: Bool = false, progress: @escaping (Stage) -> Void) throws {
        let plan = try plan(forImage: image, eraseSettings: eraseSettings)
        progress(.connecting)
        let port = try SerialPort(path: path, baud: 115_200)
        var rom = ROM(port: port)
        try rom.connect()

        let chip = try rom.chipID()
        guard chip == chipID else { throw Failure.wrongChip(chip) }

        // Over the chip's own USB port nothing feeds these two watchdogs, and they would restart
        // it in the middle of a write.
        let usbSerial = try rom.readRegister(Register.uartInUse) & 0xFF == 4
        if usbSerial {
            try rom.writeRegister(Register.wdtProtect, 0x50D8_3AA1)
            try rom.writeRegister(Register.wdtConfig0, 0)
            try rom.writeRegister(Register.wdtProtect, 0)
            try rom.writeRegister(Register.swdProtect, 0x8F1D_312A)
            try rom.writeRegister(Register.swdConfig, try rom.readRegister(Register.swdConfig) | 1 << 31)
            try rom.writeRegister(Register.swdProtect, 0)
        }

        try rom.command(.spiAttach, [UInt8](repeating: 0, count: 8), step: "attach flash")
        try rom.command(.spiSetParams, le32(0) + le32(plan.flashSize) + le32(0x10000) + le32(0x1000) + le32(0x100) + le32(0xFFFF), step: "set flash size")

        let total = plan.segments.reduce(0) { $0 + $1.data.count }
        var written = 0
        for segment in plan.segments {
            progress(.erasing)
            let blocks = segment.data.count / blockSize
            // The ROM erases the whole region before it answers.
            let eraseTimeout = 10 + 30 * Double(segment.data.count) / 1_048_576
            try rom.command(.flashBegin, le32(UInt32(segment.data.count)) + le32(UInt32(blocks)) + le32(UInt32(blockSize)) + le32(segment.offset) + le32(0),
                            timeout: eraseTimeout, step: "erase")
            for block in 0..<blocks {
                let payload = Array(segment.data[block * blockSize..<(block + 1) * blockSize])
                try rom.command(.flashData, le32(UInt32(blockSize)) + le32(UInt32(block)) + le32(0) + le32(0) + payload,
                                checksum: payload.reduce(0xEF, ^), timeout: 5, step: "write")
                written += blockSize
                progress(.writing(Double(written) / Double(total)))
            }
        }

        progress(.verifying)
        for segment in plan.segments {
            let reply = try rom.command(.spiFlashMD5, le32(segment.offset) + le32(UInt32(segment.data.count)) + le32(0) + le32(0),
                                        timeout: 10 + 8 * Double(segment.data.count) / 1_048_576, step: "verify")
            let expected = Insecure.MD5.hash(data: Data(segment.data)).map { String(format: "%02x", $0) }.joined()
            guard String(decoding: reply.prefix(32), as: UTF8.self).lowercased() == expected else { throw Failure.verifyFailed(segment.offset) }
        }

        progress(.restarting)
        // Otherwise the chip can come back up in its bootloader again.
        try? rom.writeRegister(Register.option1, 0, mask: 1)
        port.hardReset()
    }

    /// ESP32-S3 registers, as esptool names them.
    private enum Register {
        /// ROM variable: which port the bootloader is talking on (4 is USB-Serial/JTAG).
        static let uartInUse: UInt32 = 0x3FCE_F14C
        static let wdtConfig0: UInt32 = 0x6000_8098
        static let wdtProtect: UInt32 = 0x6000_80B0
        static let swdConfig: UInt32 = 0x6000_80B4
        static let swdProtect: UInt32 = 0x6000_80B8
        static let option1: UInt32 = 0x6000_812C
    }

    // MARK: - SLIP framing

    static func slipEncode(_ bytes: [UInt8]) -> [UInt8] {
        var out: [UInt8] = [0xC0]
        for byte in bytes {
            switch byte {
            case 0xC0: out += [0xDB, 0xDC]
            case 0xDB: out += [0xDB, 0xDD]
            default: out.append(byte)
            }
        }
        out.append(0xC0)
        return out
    }

    /// Takes the first whole frame out of `buffer`, or returns nil and leaves a partial frame in place.
    static func slipDecode(_ buffer: inout [UInt8]) -> [UInt8]? {
        while true {
            guard let start = buffer.firstIndex(of: 0xC0) else { buffer.removeAll(); return nil }
            guard let end = buffer[(start + 1)...].firstIndex(of: 0xC0) else {
                buffer.removeFirst(start)
                return nil
            }
            let body = buffer[(start + 1)..<end]
            // Two delimiters in a row: the first closed the previous frame.
            buffer.removeFirst(body.isEmpty ? start + 1 : end + 1)
            if body.isEmpty { continue }
            var frame: [UInt8] = []
            var escaped = false
            for byte in body {
                if escaped {
                    frame.append(byte == 0xDC ? 0xC0 : byte == 0xDD ? 0xDB : byte)
                    escaped = false
                } else if byte == 0xDB {
                    escaped = true
                } else {
                    frame.append(byte)
                }
            }
            return frame
        }
    }

    // MARK: - ROM bootloader

    enum Opcode: UInt8 {
        case flashBegin = 0x02, flashData = 0x03, sync = 0x08, writeRegister = 0x09, readRegister = 0x0A
        case spiSetParams = 0x0B, spiAttach = 0x0D, spiFlashMD5 = 0x13, securityInfo = 0x14
    }

    static func request(_ opcode: Opcode, _ data: [UInt8], checksum: UInt8 = 0) -> [UInt8] {
        slipEncode([0x00, opcode.rawValue, UInt8(data.count & 0xFF), UInt8(data.count >> 8)] + le32(UInt32(checksum)) + data)
    }

    private struct ROM {
        let port: SerialPort
        var buffer: [UInt8] = []

        /// Resets the chip into its bootloader and waits for it to answer.
        mutating func connect() throws {
            let sync = request(.sync, [0x07, 0x07, 0x12, 0x20] + [UInt8](repeating: 0x55, count: 32))
            for attempt in 0..<6 {
                // The chip's own USB port wants a different sequence from a USB-to-serial adapter.
                port.resetIntoBootloader(usbSerial: attempt % 2 == 0)
                port.discardInput()
                buffer.removeAll()
                for _ in 0..<6 {
                    port.write(sync)
                    if (try? response(to: .sync, timeout: 0.15)) != nil {
                        // The ROM answers a sync several times over.
                        Thread.sleep(forTimeInterval: 0.1)
                        port.discardInput()
                        buffer.removeAll()
                        return
                    }
                }
            }
            throw Failure.noBootloader
        }

        /// The chip's model number: 9 for the ESP32-S3.
        mutating func chipID() throws -> UInt32 {
            let info = try command(.securityInfo, [], step: "read chip ID")
            guard info.count >= 16 else { throw Failure.wrongChip(0) }
            return UInt32(word(info, 12))
        }

        mutating func readRegister(_ address: UInt32) throws -> UInt32 {
            port.write(request(.readRegister, le32(address)))
            return try response(to: .readRegister, timeout: 1, step: "read register").value
        }

        mutating func writeRegister(_ address: UInt32, _ value: UInt32, mask: UInt32 = 0xFFFF_FFFF) throws {
            try command(.writeRegister, le32(address) + le32(value) + le32(mask) + le32(0), step: "write register")
        }

        /// Sends a command and returns its reply's data, without the status bytes.
        @discardableResult
        mutating func command(_ opcode: Opcode, _ data: [UInt8], checksum: UInt8 = 0, timeout: TimeInterval = 3, step: String) throws -> [UInt8] {
            port.write(request(opcode, data, checksum: checksum))
            return try response(to: opcode, timeout: timeout, step: step).data
        }

        private mutating func response(to opcode: Opcode, timeout: TimeInterval, step: String = "sync") throws -> (value: UInt32, data: [UInt8]) {
            let deadline = Date().addingTimeInterval(timeout)
            while true {
                while let frame = slipDecode(&buffer) {
                    guard frame.count >= 8, frame[0] == 0x01, frame[1] == opcode.rawValue else { continue }
                    let value = UInt32(frame[4]) | UInt32(frame[5]) << 8 | UInt32(frame[6]) << 16 | UInt32(frame[7]) << 24
                    let data = Array(frame[8...])
                    // The ROM ends every reply with four status bytes: failed, error code, 0, 0.
                    guard data.count >= 4 else { throw Failure.timeout(step) }
                    if data[data.count - 4] != 0 { throw Failure.rejected(step, data[data.count - 3]) }
                    return (value, Array(data.dropLast(4)))
                }
                let remaining = deadline.timeIntervalSinceNow
                guard remaining > 0 else { throw Failure.timeout(step) }
                buffer += port.read(timeout: min(remaining, 0.25))
            }
        }
    }
}

/// A serial port opened raw, 8N1, with the modem lines that reset an ESP32.
final class SerialPort {
    private let fd: Int32

    init(path: String, baud: Int) throws {
        fd = open(path, O_RDWR | O_NOCTTY | O_NONBLOCK)
        guard fd >= 0 else { throw ESP32S3Flasher.Failure.cannotOpen(path, errno) }
        var options = termios()
        tcgetattr(fd, &options)
        cfmakeraw(&options)
        options.c_cflag |= tcflag_t(CLOCAL | CREAD)
        options.c_cflag &= ~tcflag_t(HUPCL)
        cfsetspeed(&options, speed_t(baud))
        tcsetattr(fd, TCSANOW, &options)
    }

    deinit { close(fd) }

    func write(_ bytes: [UInt8]) {
        var sent = 0
        while sent < bytes.count {
            let count = bytes[sent...].withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
            if count > 0 {
                sent += count
            } else if count < 0, errno == EAGAIN || errno == EINTR {
                var descriptor = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                poll(&descriptor, 1, 100)
            } else {
                return
            }
        }
    }

    /// Whatever arrives within `timeout`; empty when nothing does.
    func read(timeout: TimeInterval) -> [UInt8] {
        var descriptor = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        guard poll(&descriptor, 1, Int32(max(1, timeout * 1000))) > 0 else { return [] }
        var bytes = [UInt8](repeating: 0, count: 4096)
        let count = Darwin.read(fd, &bytes, bytes.count)
        return count > 0 ? Array(bytes[..<count]) : []
    }

    func discardInput() {
        tcflush(fd, TCIFLUSH)
    }

    /// DTR stands for GPIO0 (low starts the bootloader) and RTS for reset.
    private func setLines(dtr: Bool, rts: Bool) {
        var bits: Int32 = (dtr ? 0x002 : 0) | (rts ? 0x004 : 0)  // TIOCM_DTR, TIOCM_RTS
        _ = ioctl(fd, 0x8004_746D, &bits)  // TIOCMSET
    }

    /// Restarts the chip into its ROM bootloader. `usbSerial` is the sequence for the chip's own
    /// USB port; otherwise the one for a USB-to-serial adapter's auto-reset circuit.
    func resetIntoBootloader(usbSerial: Bool) {
        if usbSerial {
            setLines(dtr: false, rts: false)
            Thread.sleep(forTimeInterval: 0.1)
            setLines(dtr: true, rts: false)
            Thread.sleep(forTimeInterval: 0.1)
            // through (1,1) and not (0,0), so the chip sees GPIO0 low as it resets
            setLines(dtr: true, rts: true)
            setLines(dtr: false, rts: true)
            Thread.sleep(forTimeInterval: 0.1)
            setLines(dtr: false, rts: false)
        } else {
            setLines(dtr: false, rts: false)
            setLines(dtr: true, rts: true)
            setLines(dtr: false, rts: true)
            Thread.sleep(forTimeInterval: 0.1)
            setLines(dtr: true, rts: false)
            Thread.sleep(forTimeInterval: 0.05)
            setLines(dtr: false, rts: false)
        }
    }

    /// Restarts the chip into the firmware in its flash.
    func hardReset() {
        setLines(dtr: false, rts: true)
        Thread.sleep(forTimeInterval: 0.1)
        setLines(dtr: false, rts: false)
    }
}
