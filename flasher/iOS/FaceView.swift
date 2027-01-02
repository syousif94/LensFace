import SwiftUI

/// The Face tab: the watch's screen, live and touchable, its two buttons under it, and a field
/// to type a question into.
struct FaceView: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var screen: FaceScreenModel
    @ObservedObject var chats: ChatsModel
    @State private var question = ""
    @State private var showingConnection = false
    @State private var showingSettings = false
    @FocusState private var typing: Bool

    var body: some View {
        NavigationStack {
            GeometryReader { space in
                ScrollView {
                    VStack(spacing: 22) {
                        FaceMirror(model: model, screen: screen, diameter: max(180, min(space.size.width - 56, space.size.height * 0.56, 420)))
                        HStack(spacing: 7) {
                            StatusDot(status: model.status)
                            Text(model.status.title)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                        buttons
                        if model.canControl == false {
                            Text("Update the watch's firmware to touch its screen and press its buttons from here.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .multilineTextAlignment(.center)
                        }
                    }
                    .padding(.horizontal, 20)
                    .padding(.vertical, 16)
                    .frame(maxWidth: .infinity, minHeight: space.size.height)
                }
                .scrollDismissesKeyboard(.interactively)
            }
            .safeAreaInset(edge: .bottom, spacing: 0) { askBar }
            .navigationTitle(model.face?.name ?? "LensFace")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        showingSettings = true
                    } label: {
                        Label("Settings", systemImage: "slider.horizontal.3")
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingConnection = true
                    } label: {
                        Label("Connection", systemImage: "info.circle")
                    }
                }
            }
            .sheet(isPresented: $showingConnection) { ConnectionView(model: model, screen: screen) }
            .sheet(isPresented: $showingSettings) { FaceSettingsView(model: model) }
        }
    }

    /// The watch's two buttons, side by side as they sit on it.
    private var buttons: some View {
        HStack(spacing: 14) {
            FaceButton(title: "Left", caption: "Sleep or back · hold for the menu") {
                model.press(.left)
            } held: {
                model.press(.hold)
            }
            FaceButton(title: "Right", caption: "Chat or confirm") {
                model.press(.right)
            }
        }
        .frame(maxWidth: 460)
        .disabled(!model.reachable || model.canControl == false)
    }

    private var askBar: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let problem = chats.askError {
                Text(problem)
                    .font(.footnote)
                    .foregroundStyle(.red)
            }
            HStack(spacing: 10) {
                TextField("Ask the watch", text: $question, axis: .vertical)
                    .lineLimit(1...4)
                    .focused($typing)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 9)
                    .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                if chats.asking {
                    ProgressView()
                        .frame(width: 34, height: 34)
                } else {
                    Button {
                        let text = question
                        question = ""
                        typing = false
                        Task { _ = await chats.ask(text) }
                    } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 32))
                    }
                    .disabled(question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !model.reachable)
                    .accessibilityLabel("Ask")
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.bar)
    }
}

/// One of the watch's buttons: a tap presses it, and a long press holds it where holding means something.
struct FaceButton: View {
    var title: String
    var caption: String
    var pressed: () -> Void
    var held: (() -> Void)?
    @Environment(\.isEnabled) private var enabled
    @State private var down = false

    var body: some View {
        VStack(spacing: 3) {
            Text(title)
                .font(.headline)
            Text(caption)
                .font(.caption2)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .lineLimit(2, reservesSpace: true)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity)
        .background(Color(.secondarySystemBackground), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .opacity(enabled ? (down ? 0.55 : 1) : 0.45)
        .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .onTapGesture { pressed() }
        .onLongPressGesture(minimumDuration: 0.6) {
            (held ?? pressed)()
        } onPressingChanged: { down = $0 }
        .sensoryFeedback(.impact, trigger: down) { _, now in now }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { pressed() }
        .accessibilityAction(named: "Hold") { (held ?? pressed)() }
    }
}

/// The watch, drawn round, with its screen read a few times a second while this can be seen.
/// A finger on it is a finger on the watch: the touch is sent when the finger lifts, and the
/// watch plays it as it was made.
struct FaceMirror: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var screen: FaceScreenModel
    var diameter: CGFloat

    @Environment(\.scenePhase) private var phase
    @State private var viewer = UUID()
    @State private var appeared = false
    @State private var samples: [(point: CGPoint, at: Date)] = []
    @State private var finger: CGPoint?

    /// The watch's screen is this many pixels on a side.
    private static let side: CGFloat = 466
    private var bezel: CGFloat { max(4, diameter * 0.035) }

    var body: some View {
        ZStack {
            Circle()
                .fill(Color(white: 0.13))
                .overlay(Circle().strokeBorder(Color(white: 0.32), lineWidth: 1))
                .shadow(color: .black.opacity(0.28), radius: diameter * 0.045, y: diameter * 0.02)
                .accessibilityElement()
                .accessibilityLabel("Watch screen")
                .accessibilityValue(caption ?? "Live")
            Circle()
                .fill(.black)
                .padding(bezel)
                .accessibilityHidden(true)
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
            if let finger {
                Circle()
                    .fill(.white.opacity(0.35))
                    .frame(width: 44, height: 44)
                    .position(finger)
                    .allowsHitTesting(false)
            }
        }
        .frame(width: diameter, height: diameter)
        .contentShape(Circle())
        .gesture(touch, including: screen.state == .live && model.canControl != false ? .all : .none)
        .onAppear { appeared = true }
        .onDisappear { appeared = false }
        .onChange(of: appeared && phase == .active, initial: true) { _, visible in screen.setWatching(visible, by: viewer) }
    }

    private var touch: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .local)
            .onChanged { value in
                if samples.isEmpty { samples.append((value.startLocation, value.time)) }
                samples.append((value.location, value.time))
                finger = value.location
            }
            .onEnded { value in
                samples.append((value.location, value.time))
                model.touch(Self.path(of: samples, bezel: bezel, diameter: diameter))
                samples = []
                finger = nil
            }
    }

    /// The finger's way across this view as points on the watch's screen, each with the
    /// milliseconds since the finger came down: at most 48 of them, over at most six seconds.
    static func path(of samples: [(point: CGPoint, at: Date)], bezel: CGFloat, diameter: CGFloat) -> [(x: Int, y: Int, ms: Int)] {
        guard let first = samples.first else { return [] }
        let scale = side / max(1, diameter - 2 * bezel)
        let points = samples.map { sample -> (x: Int, y: Int, ms: Int) in
            let x = min(max((sample.point.x - bezel) * scale, 0), side - 1)
            let y = min(max((sample.point.y - bezel) * scale, 0), side - 1)
            return (Int(x), Int(y), min(6000, max(0, Int(sample.at.timeIntervalSince(first.at) * 1000))))
        }
        var kept = points
        if points.count > 48 {
            kept = (0..<48).map { points[$0 * (points.count - 1) / 47] }
        }
        // The watch must see the finger down for a moment, however short the tap was.
        if let last = kept.last, last.ms < 50 { kept[kept.count - 1].ms = 50 }
        return kept
    }

    private var caption: String? {
        switch screen.state {
        case .live: nil
        case .waiting: "Connecting"
        case .noWatch: "No watch"
        case .asleep: "Asleep"
        case .unsupported: "Update the watch's firmware to see its screen"
        case .refused: "The watch does not know this pairing any more"
        case .offline: model.face?.address.isEmpty == true ? "Looking for the watch" : "Offline"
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
        if screen.state == .waiting {
            ProgressView().tint(.white)
        } else {
            VStack(spacing: diameter * 0.04) {
                Image(systemName: symbol)
                    .font(.system(size: diameter * 0.16))
                    .foregroundStyle(Color(white: 0.62))
                    .accessibilityHidden(true)
                if let caption {
                    Text(caption)
                        .font(.callout)
                        .foregroundStyle(Color(white: 0.62))
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityHidden(true)
                }
                if screen.state == .asleep {
                    Button("Wake") { model.setAsleep(false) }
                        .buttonStyle(.bordered)
                        .buttonBorderShape(.capsule)
                        .tint(.white)
                }
            }
        }
    }
}
