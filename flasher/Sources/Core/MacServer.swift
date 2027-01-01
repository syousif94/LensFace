import Foundation
import Network

/// The listening socket in front of `MacService`: one request per connection, then it closes.
final class MacServer: @unchecked Sendable {
    static let preferredPort: UInt16 = 47821

    private let service: MacService
    private let queue = DispatchQueue(label: "com.syousif.LensFlash.server")
    private var listener: NWListener?
    /// Called with the port once it listens, or nil when it cannot.
    var onPort: (@Sendable (UInt16?) -> Void)?

    init(service: MacService) {
        self.service = service
    }

    /// Listens on the usual port, or on any free one when that is taken.
    func start(preferred: UInt16 = MacServer.preferredPort) {
        queue.async { self.listen(on: preferred) }
    }

    func stop() {
        queue.async {
            self.listener?.cancel()
            self.listener = nil
        }
    }

    private func listen(on port: UInt16) {
        let parameters = NWParameters.tcp
        parameters.allowLocalEndpointReuse = true
        let fallBack = { [weak self] in
            guard let self else { return }
            self.listener?.cancel()
            self.listener = nil
            if port == 0 { self.onPort?(nil) } else { self.listen(on: 0) }
        }
        guard let listener = try? NWListener(using: parameters, on: port == 0 ? .any : NWEndpoint.Port(rawValue: port) ?? .any) else {
            return fallBack()
        }
        self.listener = listener
        listener.stateUpdateHandler = { [weak self, weak listener] state in
            guard let self, let listener, self.listener === listener else { return }
            switch state {
            case .ready: self.onPort?(listener.port?.rawValue)
            case .failed, .waiting: fallBack()
            default: break
            }
        }
        listener.newConnectionHandler = { [weak self] connection in self?.serve(connection) }
        listener.start(queue: queue)
    }

    /// What has arrived on one connection so far.
    private final class Exchange: @unchecked Sendable {
        var received = Data()
        var answered = false
    }

    private func serve(_ connection: NWConnection) {
        let exchange = Exchange()
        connection.start(queue: queue)
        // A connection that never sends its request is not kept.
        queue.asyncAfter(deadline: .now() + 10) {
            if !exchange.answered { connection.cancel() }
        }
        read(connection, exchange)
    }

    private func read(_ connection: NWConnection, _ exchange: Exchange) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 64 * 1024) { [self] data, _, finished, error in
            if let data { exchange.received.append(data) }
            switch HTTPRequest.parse(exchange.received) {
            case .complete(let request):
                exchange.answered = true
                Task {
                    let response = await self.service.handle(request)
                    self.send(response, on: connection)
                }
            case .invalid(let reason):
                exchange.answered = true
                send(.failure(400, reason), on: connection)
            case .incomplete:
                if finished || error != nil { connection.cancel() } else { read(connection, exchange) }
            }
        }
    }

    private func send(_ response: HTTPResponse, on connection: NWConnection) {
        connection.send(content: response.serialized(), isComplete: true, completion: .contentProcessed { _ in connection.cancel() })
    }
}
