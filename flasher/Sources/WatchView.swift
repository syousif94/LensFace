import SwiftUI

/// The Watch section: the paired watch with its screen, or the way to pair one, and the app's
/// own settings.
struct WatchView: View {
    @ObservedObject var manager: ManagerModel
    @State private var address = ""
    @State private var addingByAddress = false
    @State private var confirmingUnpair = false
    @State private var showingLog = false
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
            if let watch = manager.paired {
                hero(watch)
                if let step = manager.pairingStep {
                    Section("Pairing with another watch") { pairing(step) }
                }
            } else {
                Section {
                    if let step = manager.pairingStep { pairing(step) } else { welcome }
                }
            }
            foundSection
            phonesSection
            Section("LensFlash") {
                Toggle("Keep running in the menu bar", isOn: $keepInMenuBar)
                Toggle("Open at login", isOn: Binding(get: { manager.openAtLogin }, set: { manager.setOpenAtLogin($0) }))
            }
        }
        .formStyle(.grouped)
        .task { await manager.hello() }
        .sheet(isPresented: $showingLog) { WatchLog(manager: manager) }
        .alert("Pair with “\(manager.phoneRequest?.phone.name ?? "iPhone")”?", isPresented: Binding(get: { manager.phoneRequest != nil }, set: { _ in }), presenting: manager.phoneRequest) { _ in
            Button("Pair") { manager.answerPhone(true) }
            Button("Don't Pair", role: .cancel) { manager.answerPhone(false) }
        } message: { request in
            Text("It shows the code \(request.code). Once paired it can see and control the watch this Mac is paired with. It cannot run commands on this Mac.")
        }
        .confirmationDialog("Unpair \(manager.paired?.name ?? "the watch")?", isPresented: $confirmingUnpair) {
            Button("Unpair", role: .destructive) { manager.unpair() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("The watch can no longer ask this Mac to run commands, and its chats, skills and scripts cannot be managed from here until it is paired again.")
        }
    }

    // MARK: - The paired watch

    private func hero(_ watch: PairedWatch) -> some View {
        Section {
            HStack(alignment: .center, spacing: 28) {
                FacePreview(screen: manager.screen, diameter: 260)
                VStack(alignment: .leading, spacing: 16) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(watch.name)
                            .font(.title.weight(.semibold))
                            .lineLimit(1)
                            .textSelection(.enabled)
                        StatusLabel(manager: manager, screen: manager.screen)
                    }
                    Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 16, verticalSpacing: 6) {
                        fact("Firmware", manager.watchState?.version)
                        fact("Wi-Fi", manager.watchState?.network)
                        fact("Address", watch.address.isEmpty ? nil : watch.address)
                        fact("OpenRouter key", manager.watchState?.hasKey.map { $0 ? "Set" : "Not set" })
                        fact("Pairing", "Paired with this Mac")
                    }
                    HStack(spacing: 8) {
                        Button("Open Setup Page") { manager.openSetupPage() }
                            .disabled(watch.address.isEmpty)
                        Button("Show Log") { showingLog = true }
                            .disabled(!manager.reachable)
                        Spacer(minLength: 0)
                        Button("Unpair…", role: .destructive) { confirmingUnpair = true }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.vertical, 12)
            .padding(.horizontal, 4)
        } footer: {
            if manager.watchState?.hasKey == false {
                Text("The watch's agent needs an OpenRouter key. Set one on the setup page.")
            }
        }
    }

    private func fact(_ name: String, _ value: String?) -> some View {
        GridRow {
            Text(name).foregroundStyle(.secondary)
            Text(value ?? "Unknown")
                .foregroundStyle(value == nil ? .secondary : .primary)
                .textSelection(.enabled)
        }
    }

    // MARK: - Pairing

    private var welcome: some View {
        ContentUnavailableView {
            Label("No watch paired", systemImage: "stopwatch")
        } description: {
            Text("Pair your LensFace to see its screen and chats here, edit its skills and scripts, and let it ask this Mac to run commands you approve.")
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
    }

    private func pairing(_ step: ManagerModel.PairingStep) -> some View {
        VStack(spacing: 12) {
            switch step {
            case .asking:
                ProgressView()
                Text("Asking the watch…").foregroundStyle(.secondary)
            case .confirming(let code):
                Text(code)
                    .font(.system(size: 64, weight: .semibold, design: .rounded).monospacedDigit())
                    .tracking(10)
                    .textSelection(.enabled)
                    .accessibilityLabel("Pairing code \(code.map(String.init).joined(separator: " "))")
                Text("Check that the watch shows the same code, then press its right button.")
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            Button("Cancel") { manager.cancelPairing() }
                .padding(.top, 4)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 24)
    }

    // MARK: - iPhones

    private var phonesSection: some View {
        Section {
            if CloudPairing.available {
                Toggle("Share the pairing through iCloud", isOn: $manager.shareOverICloud)
            }
            if manager.phones.isEmpty {
                Text("No iPhone is paired with this Mac.").foregroundStyle(.secondary)
            }
            ForEach(manager.phones) { phone in
                HStack(spacing: 12) {
                    Image(systemName: "iphone")
                        .font(.title2)
                        .foregroundStyle(.secondary)
                        .frame(width: 28)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(phone.name)
                        Text("Paired \(phone.since.formatted(date: .abbreviated, time: .omitted))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Remove") { manager.removePhone(phone.id) }
                }
                .padding(.vertical, 2)
            }
        } header: {
            Text("iPhone")
        } footer: {
            Text("LensFace on an iPhone shows the watch's screen and works it from afar, with this Mac's pairing with the watch. To pair, open LensFace on the iPhone while it is on the same network as this Mac, and choose this Mac there."
                + (CloudPairing.available ? " With sharing through iCloud on, an iPhone signed in to the same iCloud account finds the watch by itself." : " This copy of LensFlash is not signed for iCloud, so the pairing is not shared that way."))
        }
    }

    private var foundSection: some View {
        Section {
            let others = manager.discovered.filter { $0.id != manager.paired?.id }
            if others.isEmpty {
                HStack(spacing: 8) {
                    if manager.paired == nil { ProgressView().controlSize(.small) }
                    Text(manager.paired == nil ? "Looking for watches…" : "No other watches found.")
                        .foregroundStyle(.secondary)
                }
            }
            ForEach(others) { watch in
                HStack(spacing: 12) {
                    Image(systemName: "stopwatch")
                        .font(.title2)
                        .foregroundStyle(.secondary)
                        .frame(width: 28)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(watch.name)
                        Text("\(watch.address) · firmware \(watch.version)\(watch.paired ? " · paired with a Mac" : "")")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if manager.paired == nil {
                        Button("Pair") { manager.pair(address: watch.address) }
                            .buttonStyle(.borderedProminent)
                    } else {
                        Button("Pair Instead") { manager.pair(address: watch.address) }
                    }
                }
                .padding(.vertical, 2)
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
            Text(manager.paired == nil ? "On this network" : "Other watches on this network")
        } footer: {
            Text("A watch appears here when it is on the same Wi-Fi network as this Mac. Its address is also shown on its setup screen.")
        }
        .disabled(manager.pairingStep != nil)
    }
}

/// The watch's recent log lines, read when the sheet opens and on Refresh.
struct WatchLog: View {
    @ObservedObject var manager: ManagerModel
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""
    @State private var failure: String?
    @State private var loading = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Watch Log").font(.headline)
                Spacer()
                if loading { ProgressView().controlSize(.small) }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            Divider()
            Group {
                if let failure {
                    ContentUnavailableView("No log", systemImage: "text.alignleft", description: Text(failure))
                } else if text.isEmpty {
                    ContentUnavailableView(loading ? "Reading the log…" : "The log is empty", systemImage: "text.alignleft")
                } else {
                    ScrollViewReader { reader in
                        ScrollView {
                            Text(text)
                                .font(.system(.callout, design: .monospaced))
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(16)
                                .id("log")
                        }
                        // The newest lines are the last ones.
                        .onAppear { reader.scrollTo("log", anchor: .bottom) }
                        .onChange(of: text) { reader.scrollTo("log", anchor: .bottom) }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color(nsColor: .textBackgroundColor))
            Divider()
            HStack {
                Button("Refresh") { Task { await load() } }
                    .disabled(loading)
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
        .frame(minWidth: 560, idealWidth: 680, minHeight: 360, idealHeight: 460)
        .task { await load() }
    }

    private func load() async {
        guard let connection = manager.connection else {
            failure = "No watch is paired."
            return
        }
        loading = true
        defer { loading = false }
        do {
            text = try await manager.client.log(connection.address, token: connection.token)
            failure = nil
        } catch let problem as WatchFailure where problem.status == 404 {
            failure = "Update the firmware to read the watch's log from here."
        } catch {
            failure = error.localizedDescription
        }
    }
}

/// The switches that decide what the watch may do on this Mac.
struct MacAccessSettings: View {
    @ObservedObject var manager: ManagerModel
    @State private var choosingFolder = false

    var body: some View {
        Section {
            Toggle("Allow the watch to run commands on this Mac", isOn: $manager.macAccessEnabled)
            Toggle("Ask before read-only commands too", isOn: $manager.askBeforeReads)
                .disabled(!manager.macAccessEnabled)
        } header: {
            Text("Settings")
        } footer: {
            Text("Commands that only read, such as ls, grep, sed and awk, run in a sandbox that cannot write, use the network, or open or control apps. Anything else waits for you to approve it."
                + (manager.serverPort.map { " The watch reaches this Mac on port \($0)." } ?? " LensFlash could not open a port for the watch."))
        }
        Section {
            ForEach(manager.unreadableFolders, id: \.self) { path in
                HStack {
                    Label {
                        Text(path).font(.body.monospaced()).lineLimit(1).truncationMode(.middle)
                    } icon: {
                        Image(systemName: "folder.badge.minus").foregroundStyle(.secondary)
                    }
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
