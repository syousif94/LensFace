import AppKit
import Network
import ServiceManagement
import SwiftUI

/// The watch this Mac is paired with.
struct PairedWatch: Equatable {
    var id: String
    var name: String
    /// Where it was last seen; it may carry a port.
    var address: String
}

/// What the manager knows and does apart from flashing: which watches are in sight, the
/// pairing, the settings, and the commands the watch asks this Mac to run.
@MainActor
final class ManagerModel: ObservableObject, WatchLink {
    enum Section: String, CaseIterable, Identifiable {
        case watch, chats, macAccess, skills, scripts, firmware
        var id: Self { self }

        var title: String {
            switch self {
            case .watch: "Watch"
            case .chats: "Chats"
            case .macAccess: "Mac Access"
            case .skills: "Skills"
            case .scripts: "Scripts"
            case .firmware: "Firmware"
            }
        }

        var symbol: String {
            switch self {
            case .watch: "stopwatch"
            case .chats: "bubble.left.and.bubble.right"
            case .macAccess: "terminal"
            case .skills: "lightbulb"
            case .scripts: "curlybraces"
            case .firmware: "cable.connector"
            }
        }
    }

    enum PairingStep: Equatable {
        /// The watch has been asked and has not answered yet.
        case asking
        /// The watch shows this code and waits for its button.
        case confirming(code: String)
    }

    typealias Connection = WatchConnection

    static let shared = ManagerModel()

    @Published var section: Section? = .watch
    @Published var macAccessEnabled: Bool { didSet { defaults.set(macAccessEnabled, forKey: AppSettings.macAccessEnabledKey); pushSettings() } }
    @Published var askBeforeReads: Bool { didSet { defaults.set(askBeforeReads, forKey: AppSettings.askBeforeReadsKey); pushSettings() } }
    @Published var unreadableFolders: [String] { didSet { defaults.set(unreadableFolders, forKey: AppSettings.unreadableFoldersKey); pushSettings() } }
    @Published private(set) var openAtLogin = false
    /// Whether the pairing is put in the user's iCloud, where the iPhone app finds it.
    @Published var shareOverICloud: Bool { didSet { defaults.set(shareOverICloud, forKey: AppSettings.shareOverICloudKey); shareFace() } }
    /// The iPhones paired with this Mac.
    @Published private(set) var phones: [PhoneAccess.Phone] = []
    /// An iPhone that asks to pair and waits for the answer.
    @Published private(set) var phoneRequest: PhoneAccess.Request?

    @Published private(set) var discovered: [DiscoveredWatch] = []
    @Published private(set) var paired: PairedWatch?
    @Published private(set) var watchState: WatchState?
    /// Whether the paired watch answered the last time it was called.
    @Published private(set) var reachable = false
    @Published private(set) var pairingStep: PairingStep?
    /// Something that went wrong, in words for the user.
    @Published var notice: String?

    /// Every command asked for, newest first.
    @Published private(set) var records: [CommandRecord] = []
    @Published private(set) var serverPort: UInt16?

    /// Opens the main window; set by the views, which hold the way to do it.
    var openMainWindow: (() -> Void)?

    let client = WatchClient.shared
    private(set) lazy var chats = ChatsModel(manager: self)
    private(set) lazy var skills = SkillsModel(manager: self)
    private(set) lazy var scripts = ScriptsModel(manager: self)
    private(set) lazy var screen = FaceScreenModel(manager: self)
    private(set) lazy var wifiInstall = WiFiInstallModel(manager: self)

    private let defaults = AppSettings.defaults
    private let service = MacService()
    private lazy var server = MacServer(service: service)
    private let browser = WatchBrowser()
    private let network = NWPathMonitor()
    private let notifications = ApprovalNotifications()
    private var token: String?
    private var started = false
    private var pairingTask: Task<Void, Never>?
    private var timers: [Timer] = []
    private var saving: DispatchWorkItem?

    private init() {
        macAccessEnabled = defaults.bool(forKey: AppSettings.macAccessEnabledKey)
        askBeforeReads = defaults.bool(forKey: AppSettings.askBeforeReadsKey)
        unreadableFolders = defaults.stringArray(forKey: AppSettings.unreadableFoldersKey) ?? []
        shareOverICloud = defaults.bool(forKey: AppSettings.shareOverICloudKey)
    }

    var hasWatch: Bool { paired != nil }

    func refused() {
        notice = "The watch no longer knows this Mac. Unpair, then pair again."
    }

    var pending: [CommandRecord] { records.filter { $0.state == .pending } }

    var connection: Connection? {
        guard let paired, let token else { return nil }
        return Connection(id: paired.id, address: paired.address, token: token)
    }

    /// The watch whose saved chats are shown: the paired one, or the one paired last.
    var archiveWatchID: String? { paired?.id ?? defaults.string(forKey: AppSettings.lastWatchIDKey) }

    /// How the paired watch is, as far as the app can tell.
    enum WatchStatus {
        case unpaired, connected, asleep, offline

        var title: String {
            switch self {
            case .unpaired: "No watch paired"
            case .connected: "Connected"
            case .asleep: "Asleep"
            case .offline: "Offline"
            }
        }
    }

    /// The screen says whether the watch sleeps while it is being read; otherwise the watch's
    /// last account of itself does.
    var status: WatchStatus {
        guard paired != nil else { return .unpaired }
        guard reachable else { return .offline }
        let asleep = screen.isWatching ? screen.state == .asleep : watchState?.asleep == true
        return asleep ? .asleep : .connected
    }

    /// The watch answered a call made outside `hello`, or failed to.
    func heard(fromWatch answered: Bool) {
        if reachable != answered { reachable = answered }
    }

    /// One line on how things stand, for the menu bar.
    var summary: String {
        guard let paired else { return "No watch paired" }
        return reachable ? "\(paired.name) is connected" : "\(paired.name) is not reachable"
    }

    // MARK: - Starting

    func start() {
        guard !started else { return }
        started = true
        openAtLogin = SMAppService.mainApp.status == .enabled

        if let id = defaults.string(forKey: AppSettings.pairedWatchIDKey), let token = TokenStore.token(for: id) {
            let addresses = defaults.dictionary(forKey: AppSettings.watchAddressesKey) as? [String: String] ?? [:]
            self.token = token
            paired = PairedWatch(id: id, name: defaults.string(forKey: AppSettings.pairedWatchNameKey) ?? "LensFace", address: addresses[id] ?? "")
        }

        service.phones.restore(PhoneStore.load())
        service.phones.macName = PairingFlow.macName
        service.phones.onChange = { [weak self] in Task { @MainActor in self?.phonesChanged() } }
        phones = service.phones.all
        shareFace()

        service.requests.restore(CommandLogFile.load())
        records = service.requests.all().reversed()
        service.requests.onChange = { [weak self] in Task { @MainActor in self?.recordsChanged() } }
        service.onPending = { [weak self] record in Task { @MainActor in self?.notifications.post(record) } }
        pushSettings()

        notifications.onApprove = { [weak self] id in self?.approve(id) }
        notifications.onDeny = { [weak self] id in self?.deny(id) }
        notifications.onOpen = { [weak self] in self?.showMainWindow(.macAccess) }
        notifications.start()

        server.onPort = { [weak self] port in
            Task { @MainActor in
                guard let self else { return }
                self.serverPort = port
                await self.hello()
                // `LensFlash -pairWith 127.0.0.1:8099` starts pairing at launch, for trying the app
                // against the pretend watch in Tests. The watch's button must still be pressed.
                if self.paired == nil, let address = UserDefaults.standard.volatileDomain(forName: UserDefaults.argumentDomain)["pairWith"] as? String {
                    self.pair(address: address)
                }
            }
        }
        server.advertised = (id: macID, name: PairingFlow.macName, host: PairingFlow.bonjourHost)
        server.start()

        browser.onChange = { [weak self] watches in Task { @MainActor in self?.found(watches) } }
        browser.start()

        // This Mac's address may have changed whenever the network does.
        network.pathUpdateHandler = { [weak self] _ in Task { @MainActor in await self?.hello() } }
        network.start(queue: .main)

        timers = [
            Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in Task { @MainActor in await self?.hello() } },
            Timer.scheduledTimer(withTimeInterval: 5, repeats: true) { [service] _ in
                service.requests.expire()
                service.phones.expire()
            },
        ]
    }

    private func pushSettings() {
        service.settings = MacService.Settings(token: token, enabled: macAccessEnabled, askBeforeReads: askBeforeReads, unreadable: unreadableFolders)
    }

    // MARK: - iPhones

    /// What this Mac is known by to the iPhone app, whatever it is renamed to.
    private var macID: String {
        if let id = defaults.string(forKey: AppSettings.macIDKey) { return id }
        let id = UUID().uuidString
        defaults.set(id, forKey: AppSettings.macIDKey)
        return id
    }

    /// Hands the pairing as it stands to the iPhones: those paired with this Mac ask for it,
    /// and iCloud carries it to the others when that is switched on.
    private func shareFace() {
        var face: SharedFace?
        if let paired, let token {
            face = SharedFace(id: paired.id, name: paired.name, address: paired.address, token: token, mac: PairingFlow.macName,
                              at: defaults.double(forKey: AppSettings.pairedAtKey))
        }
        service.phones.face = face
        if CloudPairing.available { CloudPairing.publish(shareOverICloud ? face : nil) }
    }

    private func phonesChanged() {
        let before = phones
        phones = service.phones.all
        if phones != before { PhoneStore.save(phones) }
        let asked = service.phones.waiting
        if asked != phoneRequest {
            phoneRequest = asked
            // The question is asked in the window, so the window comes up.
            if asked != nil { showMainWindow(.watch) }
        }
    }

    func answerPhone(_ yes: Bool) {
        service.phones.answer(yes)
    }

    func removePhone(_ id: String) {
        service.phones.remove(id)
    }

    // MARK: - The window and the login item

    func showMainWindow(_ section: Section? = nil) {
        if let section { self.section = section }
        NSApp.setActivationPolicy(.regular)
        openMainWindow?()
        NSApp.activate(ignoringOtherApps: true)
    }

    func setOpenAtLogin(_ on: Bool) {
        do {
            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
        } catch {
            notice = "Could not change the login item: \(error.localizedDescription)"
        }
        openAtLogin = SMAppService.mainApp.status == .enabled
    }

    // MARK: - Watches

    private func found(_ watches: [DiscoveredWatch]) {
        discovered = watches
        // The paired watch has moved to another address: remember it, and tell the watch where the Mac is.
        if let paired, let seen = watches.first(where: { $0.id == paired.id }), seen.address != paired.address {
            self.paired?.address = seen.address
            savePairing()
            Task { await hello() }
        }
    }

    private func savePairing() {
        guard let paired else { return }
        var addresses = defaults.dictionary(forKey: AppSettings.watchAddressesKey) as? [String: String] ?? [:]
        addresses[paired.id] = paired.address
        defaults.set(addresses, forKey: AppSettings.watchAddressesKey)
        defaults.set(paired.id, forKey: AppSettings.pairedWatchIDKey)
        defaults.set(paired.id, forKey: AppSettings.lastWatchIDKey)
        defaults.set(paired.name, forKey: AppSettings.pairedWatchNameKey)
        shareFace()
    }

    /// Tells the paired watch where this Mac listens, and reads how the watch is.
    func hello() async {
        guard let connection, let port = serverPort, !connection.address.isEmpty else { return }
        do {
            try await client.hello(connection.address, token: connection.token, name: PairingFlow.macName,
                                   host: Pairing.localAddress(toward: connection.address) ?? "", port: port)
            reachable = true
            if let state = try? await client.state(connection.address), paired?.id == connection.id {
                watchState = state
                if let name = state.name, !name.isEmpty, name != paired?.name {
                    paired?.name = name
                    savePairing()
                }
            }
        } catch let failure as WatchFailure {
            reachable = false
            if failure.status == 401 { notice = "The watch no longer knows this Mac. Unpair, then pair again." }
        } catch {
            reachable = false
        }
    }

    /// Pairs with the watch at `address`, replacing any pairing there is.
    func pair(address: String) {
        let address = address.trimmingCharacters(in: .whitespaces)
        guard pairingTask == nil, !address.isEmpty else { return }
        guard let port = serverPort else {
            notice = "LensFlash could not open a port for the watch to reach."
            return
        }
        notice = nil
        pairingStep = .asking
        pairingTask = Task {
            defer {
                pairingTask = nil
                pairingStep = nil
            }
            do {
                let state = try await client.state(address)
                let id = state.id ?? discovered.first { $0.address == address }?.id ?? AppFiles.fileName(address)
                let token = Pairing.newToken()
                try await PairingFlow.pair(client: client, address: address, macName: PairingFlow.macName, port: port, token: token) { code in
                    await MainActor.run { [weak self] in self?.pairingStep = .confirming(code: code) }
                }
                if let old = connection, old.id != id {
                    try? await client.unpair(old.address, token: old.token)
                    TokenStore.remove(for: old.id)
                }
                guard TokenStore.save(token, for: id) else { throw WatchFailure(message: "The pairing could not be saved in the Keychain.") }
                self.token = token
                paired = PairedWatch(id: id, name: state.name ?? "LensFace", address: address)
                watchState = state
                defaults.set(Date().timeIntervalSince1970, forKey: AppSettings.pairedAtKey)
                savePairing()
                pushSettings()
                notifications.askPermission()
                await hello()
            } catch is CancellationError {
            } catch {
                notice = error.localizedDescription
            }
        }
    }

    func cancelPairing() {
        pairingTask?.cancel()
    }

    /// Forgets the pairing here at once, and on the watch if it can be reached.
    func unpair() {
        guard let old = paired else { return }
        let oldToken = token
        TokenStore.remove(for: old.id)
        token = nil
        paired = nil
        watchState = nil
        reachable = false
        defaults.removeObject(forKey: AppSettings.pairedWatchIDKey)
        defaults.removeObject(forKey: AppSettings.pairedWatchNameKey)
        pushSettings()
        shareFace()
        if let oldToken, !old.address.isEmpty {
            Task { try? await client.unpair(old.address, token: oldToken) }
        }
    }

    func openSetupPage() {
        guard let address = paired?.address, let url = WatchClient.url(address: address, path: "/") else { return }
        NSWorkspace.shared.open(url)
    }

    // MARK: - Commands

    func approve(_ id: String) {
        service.approve(id)
    }

    func deny(_ id: String) {
        service.deny(id)
    }

    private func recordsChanged() {
        let before = Set(pending.map(\.id))
        records = service.requests.all().reversed()
        notifications.withdraw(Array(before.subtracting(pending.map(\.id))))
        // Saved a moment later, so a burst of changes is written once.
        saving?.cancel()
        let snapshot = service.requests.all()
        let save = DispatchWorkItem { CommandLogFile.save(snapshot) }
        saving = save
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 0.5, execute: save)
    }
}
