import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// The Firmware section: writes a firmware image to a face connected by USB, or sends one to
/// the paired face over Wi-Fi.
struct FlasherView: View {
    @ObservedObject var model: FlasherModel
    @ObservedObject var manager: ManagerModel
    @ObservedObject var wifi: WiFiInstallModel
    @State private var choosingFile = false
    @State private var confirming = false
    /// The app image chosen for Wi-Fi, while the question about it is up.
    @State private var wifiImage: URL?

    var body: some View {
        Form {
            wifiSection

            Section {
                if model.ports.isEmpty {
                    Label("No face found on USB", systemImage: "cable.connector.slash")
                        .foregroundStyle(.secondary)
                } else {
                    Picker("USB port", selection: $model.selectedPort) {
                        ForEach(model.ports, id: \.self) { port in
                            Text(FlasherModel.name(ofPort: port)).tag(Optional(port))
                        }
                    }
                    .disabled(model.busy)
                }
                Picker("Version", selection: $model.source) {
                    ForEach(model.releases) { release in
                        Text(Self.title(of: release)).tag(Optional(FlasherModel.Source.release(release)))
                    }
                    if case .file(let url) = model.source {
                        Text(url.lastPathComponent).tag(Optional(FlasherModel.Source.file(url)))
                    }
                    if model.source == nil {
                        Text("None").tag(Optional<FlasherModel.Source>.none)
                    }
                }
                .disabled(model.busy)
                Toggle("Also erase saved settings", isOn: $model.eraseSettings)
                    .disabled(model.busy)
                if let activity = model.activity {
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: Self.fraction(of: activity)) { Text(Self.title(of: activity)) }
                        Text("Keep the face connected.").font(.footnote).foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 4)
                } else {
                    if let result = model.result { ResultLine(result: result) }
                    HStack {
                        Button("Choose File…") { choosingFile = true }
                        if model.releaseStatus != nil, model.releaseStatus != "Checking GitHub…" {
                            Button("Check Again") { model.fetchReleases() }
                        }
                        Spacer()
                        Button("Flash Firmware") { confirming = true }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                            .disabled(!model.canFlash)
                    }
                }
            } header: {
                Text("Over USB")
            } footer: {
                Text([model.ports.isEmpty ? "Connect the face's USB-C port to this Mac with a data cable." : nil,
                      model.releaseStatus ?? (model.eraseSettings
                          ? "The Wi-Fi network, OpenRouter key, face settings, memories and notes on the face are erased."
                          : "Settings saved on the face are kept.")]
                    .compactMap { $0 }.joined(separator: " "))
            }
        }
        .formStyle(.grouped)
        .fileImporter(isPresented: $choosingFile, allowedContentTypes: [UTType(filenameExtension: "bin") ?? .data]) { picked in
            if case .success(let url) = picked { model.choose(file: url) }
        }
        .confirmationDialog("Flash \(model.sourceName)?", isPresented: $confirming) {
            Button("Flash") { model.flash() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This replaces the firmware on \(model.selectedPort.map(FlasherModel.name(ofPort:)) ?? "the face")."
                + (model.eraseSettings ? " Its saved settings are erased too." : ""))
        }
        .confirmationDialog("Install \(wifiImage?.lastPathComponent ?? "the image") on \(manager.paired?.name ?? "the face")?",
                            isPresented: Binding(get: { wifiImage != nil }, set: { if !$0 { wifiImage = nil } }), presenting: wifiImage) { file in
            Button("Install") { wifi.install(file: file) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("The face writes the image, checks it and restarts. Its settings are kept. This takes about a minute.")
        }
    }

    // MARK: - Over Wi-Fi

    private var wifiSection: some View {
        Section {
            if let watch = manager.paired {
                LabeledContent("Face") {
                    HStack(spacing: 6) {
                        StatusDot(status: manager.status)
                        Text(watch.name)
                    }
                }
                LabeledContent("Installed version", value: manager.watchState?.version ?? "Unknown")
                if let stage = wifi.stage {
                    VStack(alignment: .leading, spacing: 4) {
                        ProgressView(value: Self.fraction(of: stage)) { Text(Self.title(of: stage)) }
                        Text("Keep the face awake and on the network.").font(.footnote).foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 4)
                } else {
                    if let result = wifi.result { ResultLine(result: result) }
                    HStack {
                        Spacer()
                        Button("Install over Wi-Fi…") { chooseWiFiImage() }
                            .disabled(!manager.reachable || model.busy)
                    }
                }
            } else {
                Label("Pair a face to update it over Wi-Fi.", systemImage: "wifi.slash")
                    .foregroundStyle(.secondary)
            }
        } header: {
            Text("Over Wi-Fi")
        } footer: {
            if manager.paired != nil {
                Text(manager.reachable
                    ? "Choose an app image, lensface-fw.bin: the file the face's own updater downloads, not the whole-flash image used over USB."
                    : "The face must be on the network to be updated over Wi-Fi.")
            }
        }
    }

    private func chooseWiFiImage() {
        let panel = NSOpenPanel()
        panel.title = "Choose an App Image"
        panel.message = "Choose the app image to install, such as lensface-fw.bin."
        panel.prompt = "Choose"
        panel.allowedContentTypes = [UTType(filenameExtension: "bin") ?? .data]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        if panel.runModal() == .OK, let url = panel.url { wifiImage = url }
    }

    private static func title(of stage: WiFiInstallModel.Stage) -> String {
        switch stage {
        case .sending(let fraction): "Sending… \(Int(fraction * 100))%"
        case .checking: "The face is checking the image…"
        case .restarting: "Restarting…"
        }
    }

    private static func fraction(of stage: WiFiInstallModel.Stage) -> Double? {
        if case .sending(let fraction) = stage { return fraction }
        return nil
    }

    // MARK: - Over USB

    private static func title(of release: FirmwareReleases.Release) -> String {
        let date = release.published.map { " · " + $0.formatted(date: .abbreviated, time: .omitted) } ?? ""
        return "LensFace \(release.version)\(date)"
    }

    private static func title(of activity: FlasherModel.Activity) -> String {
        switch activity {
        case .downloading: "Downloading…"
        case .flashing(.connecting): "Connecting…"
        case .flashing(.erasing): "Erasing…"
        case .flashing(.writing(let fraction)): "Writing… \(Int(fraction * 100))%"
        case .flashing(.verifying): "Checking…"
        case .flashing(.restarting): "Restarting…"
        }
    }

    /// nil shows a bar without a known length.
    private static func fraction(of activity: FlasherModel.Activity) -> Double? {
        switch activity {
        case .flashing(.writing(let fraction)): fraction
        case .flashing(.verifying), .flashing(.restarting): 1
        default: nil
        }
    }
}

/// How the last flash or install ended.
private struct ResultLine: View {
    var result: (text: String, isError: Bool)

    var body: some View {
        Label(result.text, systemImage: result.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
            .foregroundStyle(result.isError ? .red : .green)
            .font(.callout)
            .textSelection(.enabled)
    }
}
