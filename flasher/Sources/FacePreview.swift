import AppKit
import SwiftUI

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
        case .refused: "Pair again"
        case .offline: "Offline"
        }
    }

    private var symbol: String {
        switch screen.state {
        case .asleep: "moon.zzz.fill"
        case .unsupported: "arrow.down.circle"
        case .refused: "lock"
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
