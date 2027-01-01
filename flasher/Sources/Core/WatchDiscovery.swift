import Foundation
import Network

/// A watch seen on the network, from its Bonjour advertisement.
struct DiscoveredWatch: Identifiable, Equatable {
    /// Twelve hex characters that stay the same for one watch.
    var id: String
    var name: String
    var version: String
    /// Whether it already holds a pairing, with this Mac or another.
    var paired: Bool
    var address: String

    /// nil when the advertisement lacks the id or the address, which the app cannot do without.
    /// A `port` entry is honoured when present, for a pretend watch that is not on port 80.
    init?(name: String, txt: [String: String]) {
        guard let id = txt["id"], !id.isEmpty, let ip = txt["ip"], !ip.isEmpty else { return nil }
        self.id = id
        self.name = name
        version = txt["v"] ?? ""
        paired = txt["paired"] == "1"
        address = txt["port"].flatMap(Int.init).map { $0 == 80 ? ip : "\(ip):\($0)" } ?? ip
    }
}

/// Watches for `_lensface._tcp` on the local network. The address comes from the TXT record,
/// so the service never has to be resolved.
final class WatchBrowser: @unchecked Sendable {
    private var browser: NWBrowser?
    /// Called on the main queue with every watch in sight.
    var onChange: (@Sendable ([DiscoveredWatch]) -> Void)?

    func start() {
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: "_lensface._tcp", domain: nil), using: .tcp)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            var watches: [DiscoveredWatch] = []
            for result in results {
                guard case .service(let name, _, _, _) = result.endpoint, case .bonjour(let txt) = result.metadata,
                      let watch = DiscoveredWatch(name: name, txt: txt.dictionary),
                      !watches.contains(where: { $0.id == watch.id }) else { continue }
                watches.append(watch)
            }
            self?.onChange?(watches.sorted { $0.name < $1.name })
        }
        browser.stateUpdateHandler = { [weak self] state in
            // A failed browse (the network went away) is started again after a pause.
            if case .failed = state {
                self?.browser?.cancel()
                DispatchQueue.main.asyncAfter(deadline: .now() + 5) { self?.start() }
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }
}
