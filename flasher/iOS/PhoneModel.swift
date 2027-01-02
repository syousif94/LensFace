import Network
import SwiftUI
import UIKit

/// What the iPhone app knows and does: where the pairing with the watch comes from (iCloud, or
/// LensFlash on a Mac it paired with), where the watch is on the network, and the touches and
/// button presses sent to it.
@MainActor
final class PhoneModel: ObservableObject, WatchLink {
    /// LensFlash on a Mac that let this iPhone in.
    struct PairedMac: Codable, Equatable {
        var id: String
        var name: String
        /// Where it was last reached, with its port.
        var address: String
        var token: String
    }

    enum Source: String, Codable {
        case iCloud, mac
    }

    /// The pairing as it is kept between launches, with where it came from.
    private struct Kept: Codable {
        var face: SharedFace
        var via: Source
    }

    enum PairingStep: Equatable {
        case asking(mac: String)
        /// The Mac shows this code and waits for its user.
        case confirming(code: String, mac: String)
    }

    enum Status {
        case connected, asleep, offline, refused

        var title: String {
            switch self {
            case .connected: "Connected"
            case .asleep: "Asleep"
            case .offline: "Offline"
            case .refused: "Not let in"
            }
        }
    }

    static let shared = PhoneModel()

    /// The watch, as the Mac paired with it handed it over.
    @Published private(set) var face: SharedFace?
    @Published private(set) var via: Source?
    @Published private(set) var mac: PairedMac?
    @Published private(set) var macs: [DiscoveredMac] = []
    @Published private(set) var watchState: WatchState?
    @Published private(set) var reachable = false
    @Published private(set) var pairingStep: PairingStep?
    /// nil until a touch or a press was tried; false on firmware that takes neither.
    @Published private(set) var canControl: Bool?
    /// Something that went wrong, in words for the user.
    @Published var notice: String?
    /// Why the watch did not take a change of its settings.
    @Published private(set) var settingsProblem: String?
    @Published var useICloud: Bool {
        didSet {
            guard useICloud != oldValue else { return }
            defaults.set(useICloud, forKey: Keys.useICloud)
            if useICloud {
                adoptCloud()
            } else if via == .iCloud {
                drop()
                Task { await refreshFromMac() }
            }
        }
    }

    let client = WatchClient.shared
    private(set) lazy var chats = ChatsModel(manager: self)
    private(set) lazy var skills = SkillsModel(manager: self)
    private(set) lazy var scripts = ScriptsModel(manager: self)
    private(set) lazy var screen = FaceScreenModel(manager: self)

    private enum Keys {
        static let useICloud = "useICloud"
        static let phoneID = "phoneID"
        static let lastWatchID = "lastWatchID"
        static let face = "face"
        static let mac = "mac"
    }

    private let defaults = UserDefaults.standard
    private let faceBrowser = WatchBrowser()
    private let macBrowser = MacBrowser()
    private var seen: [DiscoveredWatch] = []
    private var started = false
    private var refusedToken: String?
    private var pairingTask: Task<Void, Never>?
    private var timer: Timer?
    /// Settings to show on the watch now, and those to have it write down afterwards.
    private var shown: [String: Any] = [:]
    private var unsaved: [String: Any] = [:]
    private var showing = false
    private var saving: Task<Void, Never>?

    private init() {
        defaults.register(defaults: [Keys.useICloud: true])
        useICloud = defaults.bool(forKey: Keys.useICloud)
    }

    // MARK: - What the watch's models ask

    var connection: WatchConnection? {
        face.map { WatchConnection(id: $0.id, address: $0.address, token: $0.token) }
    }

    var hasWatch: Bool { face != nil }

    var archiveWatchID: String? { face?.id ?? defaults.string(forKey: Keys.lastWatchID) }

    func heard(fromWatch answered: Bool) {
        if reachable != answered { reachable = answered }
    }

    /// The watch took another token since: the Mac paired again, so ask for the new one.
    func refused() {
        guard let token = face?.token, refusedToken != token else { return }
        refusedToken = token
        adoptCloud()
        Task { await refreshFromMac() }
    }

    var status: Status {
        guard reachable else { return .offline }
        if screen.state == .refused { return .refused }
        let asleep = screen.isWatching ? screen.state == .asleep : watchState?.asleep == true
        return asleep ? .asleep : .connected
    }

    // MARK: - Starting

    func start() {
        guard !started else { return }
        started = true
        if let text = TokenStore.token(for: Keys.face), let kept = try? JSONDecoder().decode(Kept.self, from: Data(text.utf8)) {
            (face, via) = (kept.face, kept.via)
        }
        if let text = TokenStore.token(for: Keys.mac) {
            mac = try? JSONDecoder().decode(PairedMac.self, from: Data(text.utf8))
        }

        faceBrowser.onChange = { [weak self] watches in Task { @MainActor in self?.found(watches) } }
        faceBrowser.start()
        macBrowser.onChange = { [weak self] macs in Task { @MainActor in self?.found(macs) } }
        macBrowser.start()

        CloudPairing.observe { [weak self] in Task { @MainActor in self?.adoptCloud() } }
        adoptCloud()
        Task {
            await refreshFromMac()
            await check()
            // `-pairWithMac 127.0.0.1:47821` asks a Mac to pair at launch, for trying the app in
            // the simulator. The Mac's user must still say yes.
            if mac == nil, let address = defaults.volatileDomain(forName: UserDefaults.argumentDomain)["pairWithMac"] as? String {
                pair(address: address, id: address, name: "Mac")
            }
        }
        timer = Timer.scheduledTimer(withTimeInterval: 8, repeats: true) { [weak self] _ in Task { @MainActor in await self?.check() } }
    }

    /// The app came to the front: what was learned before may be stale.
    func wake() {
        guard started else { return }
        adoptCloud()
        Task {
            await refreshFromMac()
            await check()
        }
    }

    // MARK: - The watch on the network

    private func found(_ watches: [DiscoveredWatch]) {
        seen = watches
        guard let face, let now = watches.first(where: { $0.id == face.id }), now.address != face.address else { return }
        self.face?.address = now.address
        keep()
        Task { await check() }
    }

    /// Asks the watch how it is, which also says whether it is there.
    func check() async {
        guard let face, !face.address.isEmpty else { return }
        guard let state = try? await client.state(face.address), self.face?.id == face.id else {
            if self.face?.id == face.id { reachable = false }
            return
        }
        // Another watch has this address now; the right one will be found by its id.
        if let id = state.id, id != face.id {
            reachable = false
            return
        }
        reachable = true
        watchState = state
        // It may have been renamed, here or on its setup page.
        if let name = state.name, !name.isEmpty, name != self.face?.name {
            self.face?.name = name
            keep()
        }
    }

    // MARK: - Where the pairing comes from

    /// Takes a pairing offered by iCloud or by the Mac, unless the one held is newer.
    private func offer(_ new: SharedFace, from source: Source) {
        var new = new
        // Where the watch was seen on this network counts for more than where the Mac saw it last.
        if let here = seen.first(where: { $0.id == new.id }) {
            new.address = here.address
        } else if let face, face.id == new.id, !face.address.isEmpty {
            new.address = face.address
        }
        if let face {
            guard new != face || via != source else { return }
            guard source == via || new.at >= face.at else { return }
        }
        let another = face?.id != new.id
        (face, via) = (new, source)
        defaults.set(new.id, forKey: Keys.lastWatchID)
        keep()
        if another {
            watchState = nil
            reachable = false
            canControl = nil
        }
        notice = nil
        Task { await check() }
    }

    private func keep() {
        guard let face, let via, let data = try? JSONEncoder().encode(Kept(face: face, via: via)) else { return }
        TokenStore.save(String(decoding: data, as: UTF8.self), for: Keys.face)
    }

    /// Forgets the watch: nothing hands its pairing over any more.
    private func drop() {
        face = nil
        via = nil
        watchState = nil
        reachable = false
        canControl = nil
        TokenStore.remove(for: Keys.face)
    }

    private func adoptCloud() {
        guard useICloud else { return }
        if let cloud = CloudPairing.read() {
            offer(cloud, from: .iCloud)
        } else if via == .iCloud {
            drop()
        }
    }

    // MARK: - LensFlash on a Mac

    private func found(_ macs: [DiscoveredMac]) {
        self.macs = macs
        guard let mac, let now = macs.first(where: { $0.id == mac.id }) else { return }
        if now.address != mac.address {
            self.mac?.address = now.address
            keepMac()
        }
        Task { await refreshFromMac() }
    }

    private func keepMac() {
        guard let mac, let data = try? JSONEncoder().encode(mac) else { return TokenStore.remove(for: Keys.mac) }
        TokenStore.save(String(decoding: data, as: UTF8.self), for: Keys.mac)
    }

    /// Asks the paired Mac which watch it is paired with now.
    func refreshFromMac() async {
        guard let mac else { return }
        do {
            let answer = try await MacClient.face(mac.address, token: mac.token)
            guard self.mac?.id == mac.id else { return }
            if answer.mac != mac.name {
                self.mac?.name = answer.mac
                keepMac()
            }
            if let face = answer.face {
                offer(face, from: .mac)
            } else if via == .mac {
                drop()
            }
        } catch let failure as MacFailure where failure.status == 401 {
            guard self.mac?.id == mac.id else { return }
            self.mac = nil
            keepMac()
            if via == .mac { drop() }
            notice = "\(mac.name) no longer knows this iPhone. Pair with it again."
            adoptCloud()
        } catch {
            // The Mac is not in reach; what it handed over last still stands.
        }
    }

    /// Pairs with LensFlash on a Mac found on the network.
    func pair(with found: DiscoveredMac) {
        pair(address: found.address, id: found.id, name: found.name)
    }

    func pair(address: String, id: String, name: String) {
        guard pairingTask == nil else { return }
        notice = nil
        pairingStep = .asking(mac: name)
        pairingTask = Task { await pairing(address: address, id: id, name: name) }
    }

    private func pairing(address: String, id: String, name: String) async {
        defer { (pairingTask, pairingStep) = (nil, nil) }
        let token = Pairing.newToken()
        do {
            let asked = try await MacClient.askToPair(address, phoneID: phoneID, name: UIDevice.current.name, token: token)
            // Both ends work the code out from the token; another one means the Mac heard something else.
            guard asked.code == Pairing.code(forToken: token) else { throw MacFailure(message: "The Mac answered with a different code. Try again.") }
            pairingStep = .confirming(code: asked.code, mac: asked.mac)
            var paired = false
            waiting: for _ in 0..<Int(PhonePairing.patience) {
                try await Task.sleep(nanoseconds: 1_000_000_000)
                switch try await MacClient.pairingState(address, token: token) {
                case "paired":
                    paired = true
                    break waiting
                case "declined": throw MacFailure(message: "Pairing was declined on \(asked.mac).")
                case "none": throw MacFailure(message: "\(asked.mac) stopped waiting. Try again.")
                default: continue
                }
            }
            guard paired else { throw MacFailure(message: "Nobody answered on \(asked.mac) in time.") }
            if let old = mac, old.id != id { try? await MacClient.unpair(old.address, token: old.token) }
            mac = PairedMac(id: id, name: asked.mac, address: address, token: token)
            keepMac()
            await refreshFromMac()
        } catch is CancellationError {
        } catch {
            notice = error.localizedDescription
        }
    }

    func cancelPairing() {
        pairingTask?.cancel()
    }

    /// Forgets the Mac here at once, and on the Mac if it can be reached.
    func unpairMac() {
        guard let old = mac else { return }
        mac = nil
        keepMac()
        if via == .mac { drop() }
        Task { try? await MacClient.unpair(old.address, token: old.token) }
        adoptCloud()
    }

    /// What this iPhone is known by to the Mac, the same every time it pairs.
    private var phoneID: String {
        if let id = defaults.string(forKey: Keys.phoneID) { return id }
        let id = UUID().uuidString
        defaults.set(id, forKey: Keys.phoneID)
        return id
    }

    // MARK: - Working the watch

    func press(_ button: WatchClient.Button) {
        send { connection in try await self.client.press(connection.address, token: connection.token, button: button) }
    }

    /// One finger's touch on the watch's screen, as points on its 466 by 466 pixels.
    func touch(_ path: [(x: Int, y: Int, ms: Int)]) {
        guard !path.isEmpty else { return }
        send { connection in try await self.client.touch(connection.address, token: connection.token, path: path) }
    }

    private func send(_ input: @escaping (WatchConnection) async throws -> Void) {
        guard let connection, !connection.address.isEmpty else { return }
        Task {
            do {
                try await input(connection)
                canControl = true
                reachable = true
            } catch let failure as WatchFailure where failure.status == 404 {
                canControl = false
            } catch let failure as WatchFailure where failure.status == 403 {
                refused()
            } catch let failure as WatchFailure {
                if failure.status == nil { reachable = false }
            } catch {}
        }
    }

    func setAsleep(_ asleep: Bool) {
        guard let address = face?.address, !address.isEmpty else { return }
        Task {
            try? await client.sleep(address, asleep)
            await check()
        }
    }

    // MARK: - Its settings

    /// Changes settings of the face (see `WatchClient.configure`). The watch shows each change
    /// as it is made and writes them down half a second after the last one, so a slider that is
    /// being dragged does not wear its memory.
    func adjust(_ key: String, to value: Any) {
        guard let address = face?.address, !address.isEmpty else { return }
        (shown[key], unsaved[key]) = (value, value)
        saving?.cancel()
        saving = Task {
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled else { return }
            let settings = unsaved
            unsaved = [:]
            do {
                try await client.configure(address, settings)
                settingsProblem = nil
                await check()
            } catch {
                settingsProblem = error.localizedDescription
            }
        }
        guard !showing else { return }
        showing = true
        Task {
            // One call at a time, each with whatever changed since the one before.
            while !shown.isEmpty {
                let settings = shown
                shown = [:]
                try? await client.configure(address, settings, saved: false)
            }
            showing = false
        }
    }

    /// Whether a change is still on its way to the watch, so what it reports is not yet the truth.
    var adjusting: Bool { showing || !unsaved.isEmpty }

    /// Calls the watch something else. Its hotspot and its `.local` address take the name too,
    /// and it leaves the network for a moment to do so. Returns the address it answers to now.
    func rename(to name: String) async throws -> String {
        guard let address = face?.address, !address.isEmpty else { throw WatchFailure(message: "The watch is not on this network.") }
        do {
            let now = try await client.rename(address, to: name)
            face?.name = now.name
            keep()
            return now.host
        } catch let failure as WatchFailure where failure.status == 404 {
            throw WatchFailure(message: "Update the watch's firmware to rename it from here.", status: 404)
        }
    }

    var setupPage: URL? {
        face.flatMap { $0.address.isEmpty ? nil : WatchClient.url(address: $0.address, path: "/") }
    }
}

/// How long the Mac waits for its user, which is how long the iPhone keeps asking.
enum PhonePairing {
    static let patience: TimeInterval = 120
}
