import SwiftUI

/// The watch's settings: how bright its screen is, how loud it speaks, the colour behind its
/// face, and what it is called.
struct FaceSettingsView: View {
    @ObservedObject var model: PhoneModel
    @Environment(\.dismiss) private var dismiss

    @State private var brightness = 0.8
    @State private var volume = 0.8
    @State private var background = Color.black
    @State private var name = ""
    @State private var renaming = false
    @State private var renameNote: String?
    @State private var renameFailed = false
    @FocusState private var naming: Bool

    /// The dimmest the watch's screen goes.
    private static let dimmest = 0.05

    var body: some View {
        NavigationStack {
            List {
                Section {
                    FatSlider(title: "Brightness", symbol: "sun.max.fill", value: $brightness, range: Self.dimmest...1)
                        .onChange(of: brightness) { _, now in
                            if model.adjusting || differs(now, from: model.watchState?.brightness) { model.adjust("brightness", to: hundredths(now)) }
                        }
                    FatSlider(title: "Volume", symbol: volume == 0 ? "speaker.slash.fill" : "speaker.wave.2.fill", value: $volume)
                        .onChange(of: volume) { _, now in
                            if model.adjusting || differs(now, from: model.watchState?.volume) { model.adjust("volume", to: hundredths(now)) }
                        }
                } footer: {
                    StatusFooter(text: model.reachable ? model.settingsProblem : "The watch is not reachable, so nothing can be changed.", isError: model.reachable)
                }
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 5, leading: 0, bottom: 5, trailing: 0))

                Section {
                    ColorPicker("Background", selection: $background, supportsOpacity: false)
                        .onChange(of: background) { _, now in
                            let hex = Self.hex(of: now)
                            if model.adjusting || hex != model.watchState?.background?.lowercased() { model.adjust("cBg", to: hex) }
                        }
                } footer: {
                    Text("The colour behind the face.")
                }

                Section {
                    HStack {
                        TextField("Name", text: $name)
                            .focused($naming)
                            .submitLabel(.done)
                            .autocorrectionDisabled()
                            .onSubmit(rename)
                        if renaming {
                            ProgressView()
                        } else {
                            Button("Rename", action: rename)
                                .disabled(!canRename)
                        }
                    }
                } header: {
                    Text("Name")
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        if let renameNote {
                            StatusFooter(text: renameNote, isError: renameFailed)
                        } else if let host = model.watchState?.host, !host.isEmpty {
                            Text("Its setup hotspot has this name, and on your network it answers at \(host).")
                        } else {
                            Text("Its setup hotspot and its .local address take this name.")
                        }
                    }
                }
            }
            .disabled(!model.reachable)
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .task {
                await model.check()
                load()
                name = model.face?.name ?? ""
            }
            // What the watch says, unless a change made here is still on its way to it.
            .onChange(of: model.watchState) { _, _ in
                if !model.adjusting { load() }
            }
            .onChange(of: model.face?.name) { _, now in
                if !naming, let now { name = now }
            }
        }
    }

    private var canRename: Bool {
        let wanted = name.trimmingCharacters(in: .whitespaces)
        return wanted != model.face?.name && wanted.utf8.count <= 32 && !wanted.contains(".")
    }

    private func rename() {
        guard canRename, !renaming else { return }
        naming = false
        renaming = true
        Task {
            do {
                let host = try await model.rename(to: name.trimmingCharacters(in: .whitespaces))
                name = model.face?.name ?? name
                renameFailed = false
                renameNote = host.isEmpty ? "Renamed." : "Renamed. Its hotspot has this name, and on your network it answers at \(host). It is off the network for a moment while it changes."
            } catch {
                renameFailed = true
                renameNote = error.localizedDescription
            }
            renaming = false
        }
    }

    private func load() {
        guard let state = model.watchState else { return }
        if let value = state.brightness, abs(value - brightness) > 0.004 { brightness = min(max(value, Self.dimmest), 1) }
        if let value = state.volume, abs(value - volume) > 0.004 { volume = min(max(value, 0), 1) }
        if let hex = state.background, hex.lowercased() != Self.hex(of: background), let colour = Self.colour(hex: hex) { background = colour }
    }

    /// Not what the watch has already, so worth sending.
    private func differs(_ value: Double, from kept: Double?) -> Bool {
        kept.map { abs($0 - value) > 0.004 } ?? true
    }

    private func hundredths(_ value: Double) -> Double {
        (value * 100).rounded() / 100
    }

    /// `#rrggbb`, as the watch keeps colours.
    static func hex(of colour: Color) -> String {
        var (red, green, blue, alpha): (CGFloat, CGFloat, CGFloat, CGFloat) = (0, 0, 0, 1)
        UIColor(colour).getRed(&red, green: &green, blue: &blue, alpha: &alpha)
        let byte = { (part: CGFloat) in Int((min(max(part, 0), 1) * 255).rounded()) }
        return String(format: "#%02x%02x%02x", byte(red), byte(green), byte(blue))
    }

    static func colour(hex: String) -> Color? {
        let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        guard digits.count == 6, let number = Int(digits, radix: 16) else { return nil }
        return Color(.sRGB, red: Double(number >> 16 & 255) / 255, green: Double(number >> 8 & 255) / 255, blue: Double(number & 255) / 255)
    }
}

/// A slider as tall as a button, filled from the left like the ones in the Home app. A finger
/// dragged sideways anywhere on it moves the level by as much as the finger moved.
struct FatSlider: View {
    var title: String
    var symbol: String
    @Binding var value: Double
    var range: ClosedRange<Double> = 0...1

    @Environment(\.isEnabled) private var enabled
    @State private var startedAt: Double?

    private var fraction: Double {
        (value - range.lowerBound) / (range.upperBound - range.lowerBound)
    }

    var body: some View {
        GeometryReader { space in
            let filled = space.size.width * fraction
            ZStack(alignment: .leading) {
                Color(.secondarySystemGroupedBackground)
                label.foregroundStyle(.primary)
                Color.primary
                    .frame(width: filled)
                // The same words in the other colour, where the filled part covers them.
                label
                    .foregroundStyle(Color(.systemBackground))
                    .mask(alignment: .leading) { Rectangle().frame(width: filled) }
            }
            .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
            .gesture(
                DragGesture(minimumDistance: 4)
                    .onChanged { drag in
                        let from = startedAt ?? fraction
                        startedAt = from
                        let now = min(max(from + drag.translation.width / max(space.size.width, 1), 0), 1)
                        value = range.lowerBound + now * (range.upperBound - range.lowerBound)
                    }
                    .onEnded { _ in startedAt = nil }
            )
        }
        .frame(height: 68)
        .opacity(enabled ? 1 : 0.5)
        .sensoryFeedback(.selection, trigger: fraction == 0 || fraction == 1)
        .accessibilityRepresentation {
            Slider(value: $value, in: range) { Text(title) }
        }
    }

    private var label: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.title3)
                .frame(width: 30)
            Text(title)
                .font(.headline)
            Spacer()
            Text("\(Int((fraction * 100).rounded()))%")
                .font(.headline)
                .monospacedDigit()
        }
        .padding(.horizontal, 18)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
