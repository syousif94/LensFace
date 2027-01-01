import Foundation

/// Installing firmware on the paired watch over Wi-Fi: the image is sent, the watch checks it
/// and restarts, and the app waits for it to come back.
@MainActor
final class WiFiInstallModel: ObservableObject {
    enum Stage: Equatable {
        /// How much of the image has been sent, from 0 to 1.
        case sending(Double)
        /// All of it is with the watch, which is writing the last of it and checking it.
        case checking
        case restarting
    }

    @Published private(set) var stage: Stage?
    @Published private(set) var result: (text: String, isError: Bool)?

    private unowned let manager: ManagerModel

    init(manager: ManagerModel) {
        self.manager = manager
    }

    var busy: Bool { stage != nil }

    /// Sends the app image in `file` to the paired watch.
    func install(file: URL) {
        guard !busy, let connection = manager.connection, let name = manager.paired?.name else { return }
        result = nil
        stage = .sending(0)
        Task { [weak self] in
            guard let self else { return }
            defer { stage = nil }
            do {
                let image = try Data(contentsOf: file)
                try await manager.client.installFirmware(connection.address, token: connection.token, image: image) { [weak self] fraction in
                    Task { @MainActor in
                        guard let self, case .sending(let before) = self.stage, fraction > before else { return }
                        self.stage = fraction >= 1 ? .checking : .sending(fraction)
                    }
                }
            } catch let failure as WatchFailure where failure.status == 404 {
                result = ("This watch's firmware cannot be updated from here yet. Update it once over USB, or from the watch's own menu.", true)
                return
            } catch {
                result = (error.localizedDescription, true)
                return
            }
            stage = .restarting
            // The watch restarts a second after it answers; then it has to join the Wi-Fi again.
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            for _ in 0..<45 {
                if let address = manager.connection?.address, let state = try? await manager.client.state(address) {
                    await manager.hello()
                    result = ("\(name) restarted and now runs firmware \(state.version ?? "of an unknown version").", false)
                    return
                }
                try? await Task.sleep(nanoseconds: 2_000_000_000)
            }
            result = ("The firmware was installed, but \(name) has not come back on the network yet.", true)
        }
    }
}
