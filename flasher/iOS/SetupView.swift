import SwiftUI

/// Shown while no watch is known: how to get the Mac's pairing, through iCloud or from the Mac itself.
struct SetupView: View {
    @ObservedObject var model: PhoneModel

    var body: some View {
        NavigationStack {
            List {
                Section {
                    VStack(spacing: 12) {
                        Image(systemName: "stopwatch")
                            .font(.system(size: 52, weight: .light))
                            .foregroundStyle(.tint)
                        Text("Find your LensFace")
                            .font(.title2.weight(.semibold))
                        Text("LensFace shows your watch's screen and works it from here. It uses the pairing your Mac has with the watch, so pair the watch in LensFlash on the Mac first.")
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12)
                }
                PairingSources(model: model)
            }
            .navigationTitle("LensFace")
            .navigationBarTitleDisplayMode(.inline)
        }
    }
}

/// The two places a pairing comes from, as sections of a list: LensFlash on a Mac on this
/// network, and iCloud.
struct PairingSources: View {
    @ObservedObject var model: PhoneModel
    @State private var confirmingUnpair = false

    var body: some View {
        if let notice = model.notice {
            Section {
                Label(notice, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
            }
        }
        if let step = model.pairingStep {
            Section { pairing(step) }
        }
        Section {
            if let mac = model.mac {
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                        .frame(width: 30)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(mac.name)
                        Text(model.via == .mac || model.face != nil ? "Paired with this iPhone" : "Paired, but it has no watch paired yet")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Unpair", role: .destructive) { confirmingUnpair = true }
                        .buttonStyle(.borderless)
                }
            }
            let others = model.macs.filter { $0.id != model.mac?.id }
            ForEach(others) { found in
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                        .frame(width: 30)
                    Text(found.name)
                    Spacer()
                    Button(model.mac == nil ? "Pair" : "Pair Instead") { model.pair(with: found) }
                        .buttonStyle(.borderedProminent)
                        .buttonBorderShape(.capsule)
                }
            }
            if model.mac == nil, others.isEmpty {
                HStack(spacing: 10) {
                    ProgressView()
                    Text("Looking for LensFlash…").foregroundStyle(.secondary)
                }
            }
        } header: {
            Text("Macs on this network")
        } footer: {
            Text("A Mac appears here while LensFlash is open on it and it is on the same Wi-Fi network as this iPhone. Pairing is confirmed on the Mac.")
        }
        .disabled(model.pairingStep != nil)
        .confirmationDialog("Unpair from \(model.mac?.name ?? "the Mac")?", isPresented: $confirmingUnpair, titleVisibility: .visible) {
            Button("Unpair", role: .destructive) { model.unpairMac() }
        } message: {
            Text("This iPhone can no longer ask that Mac for its watch.")
        }
        Section {
            Toggle("Use the pairing in iCloud", isOn: $model.useICloud)
        } header: {
            Text("iCloud")
        } footer: {
            Text(model.via == .iCloud
                 ? "The watch's pairing came through iCloud."
                 : "When LensFlash shares its pairing through iCloud, and the Mac uses the same iCloud account as this iPhone, the watch turns up here by itself.")
        }
    }

    private func pairing(_ step: PhoneModel.PairingStep) -> some View {
        VStack(spacing: 12) {
            switch step {
            case .asking(let mac):
                ProgressView()
                Text("Asking \(mac)…").foregroundStyle(.secondary)
            case .confirming(let code, let mac):
                Text(code)
                    .font(.system(size: 60, weight: .semibold, design: .rounded).monospacedDigit())
                    .tracking(8)
                    .accessibilityLabel("Pairing code \(code.map(String.init).joined(separator: " "))")
                Text("Check that LensFlash on \(mac) shows the same code, then choose Pair there.")
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            Button("Cancel") { model.cancelPairing() }
                .buttonStyle(.borderless)
                .padding(.top, 4)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 16)
    }
}

/// The watch's particulars and where its pairing comes from, as a sheet over the Face tab.
struct ConnectionView: View {
    @ObservedObject var model: PhoneModel
    @ObservedObject var screen: FaceScreenModel
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL

    var body: some View {
        NavigationStack {
            List {
                if let face = model.face {
                    Section("Watch") {
                        LabeledContent("Name", value: face.name)
                        LabeledContent("Status") {
                            HStack(spacing: 6) {
                                StatusDot(status: model.status)
                                Text(model.status.title)
                            }
                        }
                        LabeledContent("Firmware", value: model.watchState?.version ?? "Unknown")
                        LabeledContent("Wi-Fi", value: model.watchState?.network ?? "Unknown")
                        LabeledContent("Address", value: face.address.isEmpty ? "Not found yet" : face.address)
                        LabeledContent("Paired with", value: face.mac)
                        if let page = model.setupPage {
                            Button("Open Setup Page") { openURL(page) }
                        }
                    }
                }
                PairingSources(model: model)
            }
            .navigationTitle("Connection")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}
