import Foundation

/// One picture of the watch's screen, as `GET /api/screen` sends it: the bytes `LFS1`, the width
/// and the height as 16-bit little-endian numbers, then runs of five bytes until the end, each
/// a count (16-bit little-endian) and the red, green and blue of that many pixels. The runs fill
/// the picture from left to right, top to bottom.
struct ScreenFrame: Equatable {
    enum Failure: Error, Equatable {
        /// Not the four letters, or too short to say its size.
        case notAFrame
        /// A side of zero, or longer than `maxSide`.
        case badSize
        /// The runs stop before the picture is full, or the last run is cut.
        case truncated
        /// The runs hold more pixels than the picture has.
        case tooManyPixels
    }

    /// The watch's screen is 466 on a side; nothing near this is expected.
    static let maxSide = 1024

    var width: Int
    var height: Int
    /// `width * height * 4` bytes: red, green, blue and 255 for every pixel, row by row.
    var rgba: Data

    static func decode(_ data: Data) throws -> ScreenFrame {
        let bytes = [UInt8](data)
        guard bytes.count >= 8, bytes[0...3].elementsEqual("LFS1".utf8) else { throw Failure.notAFrame }
        let width = Int(bytes[4]) | Int(bytes[5]) << 8
        let height = Int(bytes[6]) | Int(bytes[7]) << 8
        guard (1...maxSide).contains(width), (1...maxSide).contains(height) else { throw Failure.badSize }
        guard (bytes.count - 8) % 5 == 0 else { throw Failure.truncated }

        let pixels = width * height
        var rgba = [UInt8](repeating: 255, count: pixels * 4)
        var filled = 0
        var at = 8
        while at < bytes.count {
            let count = Int(bytes[at]) | Int(bytes[at + 1]) << 8
            guard filled + count <= pixels else { throw Failure.tooManyPixels }
            let (red, green, blue) = (bytes[at + 2], bytes[at + 3], bytes[at + 4])
            var offset = filled * 4
            for _ in 0..<count {
                rgba[offset] = red
                rgba[offset + 1] = green
                rgba[offset + 2] = blue
                offset += 4
            }
            filled += count
            at += 5
        }
        guard filled == pixels else { throw Failure.truncated }
        return ScreenFrame(width: width, height: height, rgba: Data(rgba))
    }
}
