import SwiftUI
import UniformTypeIdentifiers

@main
struct FlasherApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var model = FlasherModel()

    var body: some Scene {
        Window("Lensed Face Flasher", id: "main") {
            FlasherView(model: model)
                .onAppear { model.start() }
        }
        .windowResizability(.contentSize)
        .commands { CommandGroup(replacing: .newItem) {} }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

struct FlasherView: View {
    @ObservedObject var model: FlasherModel
    @State private var choosingFile = false
    @State private var confirming = false

    var body: some View {
        Form {
            Section {
                if model.ports.isEmpty {
                    Label("No face found", systemImage: "cable.connector.slash")
                        .foregroundStyle(.secondary)
                } else {
                    Picker("USB port", selection: $model.selectedPort) {
                        ForEach(model.ports, id: \.self) { port in
                            Text(FlasherModel.name(ofPort: port)).tag(Optional(port))
                        }
                    }
                }
            } header: {
                Text("Face")
            } footer: {
                if model.ports.isEmpty {
                    Text("Connect the face's USB-C port to this Mac with a data cable.")
                }
            }

            Section {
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
                HStack {
                    Button("Choose File…") { choosingFile = true }
                    if model.releaseStatus != nil, model.releaseStatus != "Checking GitHub…" {
                        Button("Check Again") { model.fetchReleases() }
                    }
                }
                Toggle("Also erase saved settings", isOn: $model.eraseSettings)
            } header: {
                Text("Firmware")
            } footer: {
                Text(model.releaseStatus ?? (model.eraseSettings
                    ? "The Wi-Fi network, OpenRouter key, face settings, memories and notes on the face are erased."
                    : "Settings saved on the face are kept."))
            }
            .disabled(model.busy)

            Section {
                if let activity = model.activity {
                    ProgressView(value: Self.fraction(of: activity)) { Text(Self.title(of: activity)) }
                    Text("Keep the face connected.").font(.footnote).foregroundStyle(.secondary)
                } else {
                    HStack {
                        if let result = model.result {
                            Label(result.text, systemImage: result.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                                .foregroundStyle(result.isError ? .red : .green)
                                .font(.callout)
                                .textSelection(.enabled)
                        }
                        Spacer()
                        Button("Flash Firmware") { confirming = true }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                            .disabled(!model.canFlash)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 480)
        .fixedSize(horizontal: false, vertical: true)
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
    }

    private static func title(of release: FirmwareReleases.Release) -> String {
        let date = release.published.map { " · " + $0.formatted(date: .abbreviated, time: .omitted) } ?? ""
        return "Lensed Face \(release.version)\(date)"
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
