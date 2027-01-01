import Foundation

/// What the window shows: the faces on USB, the firmware to write, and how a flash is going.
@MainActor
final class FlasherModel: ObservableObject {
    enum Source: Hashable {
        case release(FirmwareReleases.Release)
        case file(URL)
    }

    enum Activity: Equatable {
        case downloading
        case flashing(ESP32S3Flasher.Stage)
    }

    @Published private(set) var ports: [String] = []
    @Published var selectedPort: String?
    @Published private(set) var releases: [FirmwareReleases.Release] = []
    /// Why there are no releases to pick, or nil while there are.
    @Published private(set) var releaseStatus: String? = "Checking GitHub…"
    @Published var source: Source?
    @Published var eraseSettings = false
    @Published private(set) var activity: Activity?
    @Published private(set) var result: (text: String, isError: Bool)?

    private var timer: Timer?

    var busy: Bool { activity != nil }
    var canFlash: Bool { !busy && selectedPort != nil && source != nil }

    func start() {
        // The window can appear more than once; the scanning starts only once.
        guard timer == nil else { return }
        scan()
        fetchReleases()
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.scan() }
        }
    }

    // MARK: - Faces

    private func scan() {
        guard !busy else { return }
        let found = ESP32S3Flasher.serialPorts()
        guard found != ports else { return }
        ports = found
        if selectedPort.map(found.contains) != true { selectedPort = found.first }
    }

    static func name(ofPort port: String) -> String {
        String(port.dropFirst("/dev/cu.".count))
    }

    // MARK: - Firmware

    func fetchReleases() {
        releaseStatus = "Checking GitHub…"
        var request = URLRequest(url: FirmwareReleases.listURL, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        Task {
            do {
                let (data, response) = try await URLSession.shared.data(for: request)
                let status = (response as? HTTPURLResponse)?.statusCode ?? 0
                guard status == 200 else {
                    releaseStatus = "GitHub answered with error \(status). Try again later, or choose a file."
                    return
                }
                releases = FirmwareReleases.parse(data)
                releaseStatus = releases.isEmpty ? "No firmware has been released yet. Choose a file instead." : nil
                if source == nil, let newest = releases.first { source = .release(newest) }
            } catch {
                releaseStatus = "Could not reach GitHub: \(error.localizedDescription)"
            }
        }
    }

    func choose(file: URL) {
        source = .file(file)
        result = nil
    }

    var sourceName: String {
        switch source {
        case .release(let release): "LensFace \(release.version)"
        case .file(let url): url.lastPathComponent
        case nil: "firmware"
        }
    }

    // MARK: - Flashing

    func flash() {
        guard canFlash, let port = selectedPort, let source else { return }
        result = nil
        let erase = eraseSettings
        Task {
            do {
                let image: [UInt8]
                switch source {
                case .file(let url):
                    image = [UInt8](try Data(contentsOf: url))
                case .release(let release):
                    if !FirmwareReleases.isDownloaded(release) { activity = .downloading }
                    image = try await Self.image(of: release)
                }
                // refuse a wrong file before the face is touched
                _ = try ESP32S3Flasher.plan(forImage: image, eraseSettings: erase)
                activity = .flashing(.connecting)
                try await Self.write(image, to: port, eraseSettings: erase) { stage in
                    Task { @MainActor in
                        if self.activity != nil { self.activity = .flashing(stage) }
                    }
                }
                result = ("\(sourceName) is written and checked. The face has restarted.", false)
            } catch {
                result = (error.localizedDescription, true)
            }
            activity = nil
        }
    }

    /// The release's image, downloaded once and kept.
    private nonisolated static func image(of release: FirmwareReleases.Release) async throws -> [UInt8] {
        let file = FirmwareReleases.cachedFile(for: release)
        if FirmwareReleases.isDownloaded(release) { return [UInt8](try Data(contentsOf: file)) }
        let (data, response) = try await URLSession.shared.data(from: release.url)
        guard (response as? HTTPURLResponse)?.statusCode == 200, data.count == release.size else { throw URLError(.badServerResponse) }
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: file, options: .atomic)
        return [UInt8](data)
    }

    private nonisolated static func write(_ image: [UInt8], to port: String, eraseSettings: Bool, progress: @escaping @Sendable (ESP32S3Flasher.Stage) -> Void) async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
            DispatchQueue.global(qos: .userInitiated).async {
                var lastPercent = -1
                do {
                    try ESP32S3Flasher.flash(image: image, port: port, eraseSettings: eraseSettings) { stage in
                        // one update per percent is plenty
                        if case .writing(let fraction) = stage {
                            guard Int(fraction * 100) != lastPercent else { return }
                            lastPercent = Int(fraction * 100)
                        }
                        progress(stage)
                    }
                    done.resume()
                } catch {
                    done.resume(throwing: error)
                }
            }
        }
    }
}
