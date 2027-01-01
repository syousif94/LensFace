import AppKit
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
        case offline
    }

    @Published private(set) var image: CGImage?
    @Published private(set) var state: State = .waiting

    private unowned let manager: ManagerModel
    private var viewers: Set<UUID> = []
    private var polling: Task<Void, Never>?
    private var lastBytes: Data?

    init(manager: ManagerModel) {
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
            show(nil, manager.paired == nil ? .noWatch : .offline)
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

/// The watch, drawn round: its screen inside a thin dark bezel. The screen is live while this
/// view is in a window that can be seen.
struct FacePreview: View {
    @ObservedObject var screen: FaceScreenModel
    var diameter: CGFloat = 260

    @State private var viewer = UUID()
    @State private var visible = false

    private var bezel: CGFloat { max(3, diameter * 0.035) }

    var body: some View {
        ZStack {
            // The case of the watch: dark whatever the appearance, as the thing itself is.
            Circle()
                .fill(Color(white: 0.13))
                .overlay(Circle().strokeBorder(Color(white: 0.32), lineWidth: max(0.5, diameter / 260)))
                .shadow(color: .black.opacity(0.28), radius: diameter * 0.045, y: diameter * 0.02)
            Circle()
                .fill(.black)
                .padding(bezel)
            if let image = screen.image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .interpolation(.high)
                    .clipShape(Circle())
                    .padding(bezel)
            } else {
                placeholder
                    .padding(bezel + diameter * 0.12)
            }
        }
        .frame(width: diameter, height: diameter)
        .background(WindowVisibility { visible = $0 })
        .onChange(of: visible) { _, now in screen.setWatching(now, by: viewer) }
        .onDisappear { screen.setWatching(false, by: viewer) }
        .accessibilityElement()
        .accessibilityLabel("Watch screen")
        .accessibilityValue(caption ?? "Live")
    }

    private var caption: String? {
        switch screen.state {
        case .live: nil
        case .waiting: "Connecting"
        case .noWatch: "No watch paired"
        case .asleep: "Asleep"
        case .unsupported: "Update the firmware for a live preview"
        case .offline: "Offline"
        }
    }

    private var symbol: String {
        switch screen.state {
        case .asleep: "moon.zzz.fill"
        case .unsupported: "arrow.down.circle"
        case .offline: "wifi.slash"
        default: "stopwatch"
        }
    }

    /// Drawn on the watch's black screen, so in light greys whatever the appearance.
    @ViewBuilder private var placeholder: some View {
        let small = diameter < 140
        if screen.state == .waiting {
            ProgressView().controlSize(.small).colorScheme(.dark)
        } else {
            VStack(spacing: diameter * 0.04) {
                Image(systemName: symbol)
                    .font(.system(size: diameter * (small ? 0.3 : 0.17), weight: .regular))
                    .foregroundStyle(Color(white: 0.62))
                if !small, let caption {
                    Text(caption)
                        .font(.callout)
                        .foregroundStyle(Color(white: 0.62))
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}

/// Tells whether the window this view sits in can be seen: not closed, not minimized, not
/// wholly covered, not on another Space.
private struct WindowVisibility: NSViewRepresentable {
    var onChange: (Bool) -> Void

    func makeNSView(context: Context) -> Probe {
        let probe = Probe()
        probe.onChange = onChange
        return probe
    }

    func updateNSView(_ probe: Probe, context: Context) {
        probe.onChange = onChange
    }

    static func dismantleNSView(_ probe: Probe, coordinator: ()) {
        probe.stop()
    }

    final class Probe: NSView {
        var onChange: ((Bool) -> Void)?
        private var observer: NSObjectProtocol?
        private var last: Bool?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let observer { NotificationCenter.default.removeObserver(observer) }
            observer = nil
            if let window {
                observer = NotificationCenter.default.addObserver(forName: NSWindow.didChangeOcclusionStateNotification, object: window, queue: .main) { [weak self] _ in
                    self?.report()
                }
            }
            report()
            // The view can arrive before its window is on screen, and a window that comes up
            // already in sight sends no notice of it.
            for delay in [0.3, 1.0] {
                DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in self?.report() }
            }
        }

        func stop() {
            if let observer { NotificationCenter.default.removeObserver(observer) }
            observer = nil
            onChange = nil
        }

        private func report() {
            var visible = window.map { $0.isVisible && $0.occlusionState.contains(.visible) } ?? false
            #if DEBUG
            if DebugSnapshots.asked { visible = window?.isVisible ?? false }
            #endif
            guard visible != last else { return }
            last = visible
            // Not in the middle of a view update.
            DispatchQueue.main.async { [weak self] in self?.onChange?(visible) }
        }
    }
}
