import CoreGraphics
import Foundation
import SwiftUI

/// What the paired watch's screen shows right now, read a few times a second for as long as
/// some view on screen wants it.
@MainActor
final class FaceScreenModel: ObservableObject {
    enum State: Equatable {
        /// No watch is paired.
        case noWatch
        /// Asked, not answered yet.
        case waiting
        case live
        /// The watch's screen is off.
        case asleep
        /// The firmware is too old to send its screen.
        case unsupported
        /// The watch no longer takes this pairing's token.
        case refused
        case offline
    }

    @Published private(set) var image: CGImage?
    @Published private(set) var state: State = .waiting

    private unowned let manager: any WatchLink
    private var viewers: Set<UUID> = []
    private var polling: Task<Void, Never>?
    private var lastBytes: Data?

    init(manager: any WatchLink) {
        self.manager = manager
    }

    /// Whether the screen is being read at the moment.
    var isWatching: Bool { polling != nil }

    /// A view that shows the screen says when it can be seen and when it no longer can.
    /// Nothing is asked of the watch while no view is watching.
    func setWatching(_ watching: Bool, by viewer: UUID) {
        if watching { viewers.insert(viewer) } else { viewers.remove(viewer) }
        if viewers.isEmpty {
            polling?.cancel()
            polling = nil
            // What was last seen says nothing about the watch now.
            show(nil, .waiting)
        } else if polling == nil {
            polling = Task { [weak self] in await self?.poll() }
        }
    }

    /// One request at a time: the next is only made once the last has been answered. The pause
    /// is counted from the start of a read, so a live screen is read about four times a second
    /// however long a read takes, with a short rest at least between two reads.
    private func poll() async {
        while !Task.isCancelled {
            let started = Date()
            let pause = await refresh()
            let rest = max(0.05, pause - Date().timeIntervalSince(started))
            try? await Task.sleep(nanoseconds: UInt64(rest * 1_000_000_000))
        }
    }

    /// Reads the screen once; answers how long to wait before the next read.
    private func refresh() async -> Double {
        guard let connection = manager.connection, !connection.address.isEmpty else {
            show(nil, manager.hasWatch ? .offline : .noWatch)
            return 1
        }
        do {
            let bytes = try await manager.client.screen(connection.address, token: connection.token)
            guard !Task.isCancelled, manager.connection?.id == connection.id else { return 0.25 }
            if bytes != lastBytes || image == nil {
                let picture = try await Self.picture(of: bytes)
                lastBytes = bytes
                show(picture, .live)
            } else if state != .live {
                state = .live
            }
            manager.heard(fromWatch: true)
            return 0.25
        } catch let failure as WatchFailure where failure.status == 409 {
            show(nil, .asleep)
            manager.heard(fromWatch: true)
            return 1
        } catch let failure as WatchFailure where failure.status == 404 {
            show(nil, .unsupported)
            manager.heard(fromWatch: true)
            return 10
        } catch let failure as WatchFailure where failure.status == 403 {
            show(nil, .refused)
            manager.heard(fromWatch: true)
            manager.refused()
            return 5
        } catch let failure as WatchFailure {
            show(nil, .offline)
            // An answer of any kind means the watch is there; none means it is not.
            if failure.status == nil { manager.heard(fromWatch: false) }
            return 3
        } catch {
            // The watch answered with something that is not a picture.
            show(nil, .offline)
            return 3
        }
    }

    private func show(_ picture: CGImage?, _ new: State) {
        if picture == nil { lastBytes = nil }
        if image !== picture { image = picture }
        if state != new { state = new }
    }

    /// Unpacked away from the main thread.
    private nonisolated static func picture(of bytes: Data) async throws -> CGImage {
        try await Task.detached(priority: .userInitiated) {
            let frame = try ScreenFrame.decode(bytes)
            guard let provider = CGDataProvider(data: frame.rgba as CFData),
                  let image = CGImage(width: frame.width, height: frame.height, bitsPerComponent: 8, bitsPerPixel: 32,
                                      bytesPerRow: frame.width * 4, space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                                      provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
            else { throw ScreenFrame.Failure.notAFrame }
            return image
        }.value
    }
}
