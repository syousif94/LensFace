import SwiftUI

/// The Watch section: the paired watch, the watches in sight, and the app's own settings.
struct WatchView: View {
    @ObservedObject var manager: ManagerModel
    @State private var address = ""
    @State private var addingByAddress = false
    @State private var confirmingUnpair = false
    @AppStorage(AppSettings.keepInMenuBarKey, store: AppSettings.defaults) private var keepInMenuBar = true

    var body: some View {
        Form {
            if let notice = manager.notice {
                Section {
                    Label(notice, systemImage: "exclamationmark.triangle.fill")
                        .foregroundStyle(.red)
                        .textSelection(.enabled)
                }
            }
            pairedSection
            if let step = manager.pairingStep { pairingSection(step) }
            foundSection
            Section("LensFlash") {
                Toggle("Keep running in the menu bar", isOn: $keepInMenuBar)
                Toggle("Open at login", isOn: Binding(get: { manager.openAtLogin }, set: { manager.setOpenAtLogin($0) }))
            }
            MacAccessSettings(manager: manager)
        }
        .formStyle(.grouped)
        .task { await manager.hello() }
        .confirmationDialog("Unpair \(manager.paired?.name ?? "the watch")?", isPresented: $confirmingUnpair) {
            Button("Unpair", role: .destructive) { manager.unpair() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The watch can no longer ask this Mac to run commands, and its chats, skills and scripts cannot be managed from here until it is paired again.")
        }
    }

    @ViewBuilder private var pairedSection: some View {
        if let watch = manager.paired {
            Section {
                LabeledContent("Name", value: watch.name)
                LabeledContent("Status") {
                    Label(manager.reachable ? "Connected" : "Not reachable", systemImage: manager.reachable ? "checkmark.circle.fill" : "wifi.slash")
                        .foregroundStyle(manager.reachable ? .green : .secondary)
                }
                LabeledContent("Address", value: watch.address.isEmpty ? "Unknown" : watch.address)
                if let state = manager.watchState {
                    LabeledContent("Firmware", value: state.version ?? "Unknown")
                    LabeledContent("Wi-Fi network", value: state.network ?? "Unknown")
                    LabeledContent("OpenRouter key", value: state.hasKey == true ? "Set" : "Not set")
                }
                HStack {
                    Button("Open Setup Page") { manager.openSetupPage() }
                        .disabled(watch.address.isEmpty)
                    Spacer()
                    Button("Unpair", role: .destructive) { confirmingUnpair = true }
                }
            } header: {
                Text("Paired watch")
            } footer: {
                if manager.watchState?.hasKey == false {
                    Text("The watch's agent needs an OpenRouter key. Set one on the setup page.")
                }
            }
        }
    }

    private func pairingSection(_ step: ManagerModel.PairingStep) -> some View {
        Section("Pairing") {
            switch step {
            case .asking:
                HStack {
                    ProgressView().controlSize(.small)
                    Text("Asking the watch…")
                }
            case .confirming(let code):
                VStack(alignment: .leading, spacing: 6) {
                    Text(code).font(.system(size: 40, weight: .semibold, design: .monospaced))
                    Text("Check that the watch shows \(code), then press its right button.")
                }
            }
            Button("Cancel") { manager.cancelPairing() }
        }
    }

    private var foundSection: some View {
        Section {
            let others = manager.discovered.filter { $0.id != manager.paired?.id }
            if others.isEmpty {
                Text(manager.paired == nil ? "Looking for watches…" : "No other watches found.")
                    .foregroundStyle(.secondary)
            }
            ForEach(others) { watch in
                HStack {
                    VStack(alignment: .leading) {
                        Text(watch.name)
                        Text("\(watch.address) · firmware \(watch.version)\(watch.paired ? " · paired with a Mac" : "")")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button(manager.paired == nil ? "Pair" : "Pair Instead") { manager.pair(address: watch.address) }
                }
            }
            if addingByAddress {
                HStack {
                    TextField("Address", text: $address, prompt: Text("192.168.1.50"))
                        .onSubmit { manager.pair(address: address) }
                    Button("Pair") { manager.pair(address: address) }
                        .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            } else {
                Button("Add by Address…") { addingByAddress = true }
            }
        } header: {
            Text("On this network")
        } footer: {
            Text("A watch appears here when it is on the same Wi-Fi network as this Mac. Its address is also shown on its setup screen.")
        }
        .disabled(manager.pairingStep != nil)
    }
}

/// The switches that decide what the watch may do on this Mac.
struct MacAccessSettings: View {
    @ObservedObject var manager: ManagerModel
    @State private var folder = ""
    @State private var choosingFolder = false

    var body: some View {
        Section {
            Toggle("Allow the watch to run commands on this Mac", isOn: $manager.macAccessEnabled)
            Toggle("Ask before read-only commands too", isOn: $manager.askBeforeReads)
                .disabled(!manager.macAccessEnabled)
        } header: {
            Text("Mac access")
        } footer: {
            Text("Commands that only read, such as ls, grep, sed and awk, run in a sandbox that cannot write, use the network, or open or control apps. Anything else waits for you to approve it."
                + (manager.serverPort.map { " The watch reaches this Mac on port \($0)." } ?? " LensFlash could not open a port for the watch."))
        }
        Section {
            ForEach(manager.unreadableFolders, id: \.self) { path in
                HStack {
                    Text(path).font(.body.monospaced()).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Button {
                        manager.unreadableFolders.removeAll { $0 == path }
                    } label: {
                        Image(systemName: "minus.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("Let the agent read this folder again")
                }
            }
            Button("Add Folder…") { choosingFolder = true }
        } header: {
            Text("Folders the agent can't read")
        } footer: {
            Text("Always hidden from read-only commands: ~/.ssh, ~/.aws, ~/.gnupg, ~/.config/gh, ~/.netrc, and the Keychains and Cookies folders in ~/Library. A command you approve is not held to this.")
        }
        .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { picked in
            if case .success(let url) = picked, !manager.unreadableFolders.contains(url.path) {
                manager.unreadableFolders.append(url.path)
            }
        }
    }
}
