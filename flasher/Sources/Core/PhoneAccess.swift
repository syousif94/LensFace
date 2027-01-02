import Foundation

/// The iPhones this Mac has let in, and what the Mac answers them. An iPhone asks to pair with
/// a token it made up; the Mac shows the code worked out from it, which the iPhone shows too,
/// and the user says yes on the Mac. From then on the iPhone may ask for the pairing with the
/// watch, which is all it is given.
///
/// | Method | Path              | Body / answer |
/// |--------|-------------------|---------------|
/// | POST   | `/v1/phone/pair`  | `{id, name, token}` → `{code, mac}`; the Mac asks its user |
/// | GET    | `/v1/phone/pair`  | → `{state}`: waiting, paired, declined or none |
/// | GET    | `/v1/phone/face`  | → `{mac, face}`: the paired watch (`SharedFace`), or no `face` |
/// | POST   | `/v1/phone/unpair`| the Mac forgets this iPhone |
///
/// All but the first need the iPhone's token as `Authorization: Bearer`.
final class PhoneAccess: @unchecked Sendable {
    struct Phone: Codable, Equatable, Identifiable {
        /// The iPhone's own name for itself, the same every time it asks.
        var id: String
        var name: String
        var token: String
        var since: Date
    }

    /// An iPhone that asked and has not been answered, or was turned down.
    struct Request: Equatable {
        var phone: Phone
        var code: String
        var declined = false
    }

    /// How long a request waits for the user.
    static let patience: TimeInterval = 120

    /// Called on some background thread when the phones or the waiting request change.
    var onChange: (@Sendable () -> Void)?

    private let lock = NSLock()
    private var phones: [Phone] = []
    private var request: Request?
    private var sharedFace: SharedFace?
    private var name = "Mac"

    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }

    var all: [Phone] { locked { phones } }

    /// The request the user has yet to answer.
    var waiting: Request? {
        locked { request.flatMap { !$0.declined && Date().timeIntervalSince($0.phone.since) < Self.patience ? $0 : nil } }
    }

    /// The watch handed to the iPhones; nil while none is paired.
    var face: SharedFace? {
        get { locked { sharedFace } }
        set { locked { sharedFace = newValue } }
    }

    var macName: String {
        get { locked { name } }
        set { locked { name = newValue } }
    }

    func restore(_ saved: [Phone]) {
        locked { phones = saved }
    }

    func handle(_ request: HTTPRequest) -> HTTPResponse {
        switch (request.method, request.path) {
        case ("POST", "/v1/phone/pair"): return ask(request)
        case ("GET", "/v1/phone/pair"): return HTTPResponse(json: ["state": state(of: request.bearerToken ?? "")])
        case ("GET", "/v1/phone/face"):
            guard known(request.bearerToken) != nil else { return .failure(401, "This iPhone is not paired with LensFlash") }
            var answer: [String: Any] = ["mac": macName]
            if let face { answer["face"] = face.dictionary }
            return HTTPResponse(json: answer)
        case ("POST", "/v1/phone/unpair"):
            guard let phone = known(request.bearerToken) else { return .failure(401, "This iPhone is not paired with LensFlash") }
            remove(phone.id)
            return HTTPResponse(json: ["ok": true])
        default: return .failure(404, "No such address")
        }
    }

    private func ask(_ request: HTTPRequest) -> HTTPResponse {
        guard let body = (try? JSONSerialization.jsonObject(with: request.body)) as? [String: Any],
              let token = body["token"] as? String, Pairing.isToken(token),
              let id = body["id"] as? String, (1...64).contains(id.count) else {
            return .failure(400, "The request needs an id and a token of 32 to 128 letters and digits")
        }
        var name = String((body["name"] as? String ?? "").filter { !$0.isNewline && $0 != "\t" }.prefix(40))
        if name.isEmpty { name = "An iPhone" }
        let asked = Request(phone: Phone(id: id, name: name, token: token, since: Date()), code: Pairing.code(forToken: token))
        locked { self.request = asked }
        onChange?()
        return HTTPResponse(json: ["code": asked.code, "mac": macName])
    }

    private func known(_ token: String?) -> Phone? {
        guard let token else { return nil }
        return locked { phones.first { Pairing.sameToken($0.token, token) } }
    }

    private func state(of token: String) -> String {
        if known(token) != nil { return "paired" }
        return locked {
            guard let request, Pairing.sameToken(request.phone.token, token) else { return "none" }
            if request.declined { return "declined" }
            return Date().timeIntervalSince(request.phone.since) < Self.patience ? "waiting" : "none"
        }
    }

    /// The user's answer to the waiting request. An iPhone that pairs again replaces its old entry.
    func answer(_ yes: Bool) {
        locked {
            guard var asked = request, !asked.declined else { return }
            if yes, Date().timeIntervalSince(asked.phone.since) < Self.patience {
                phones.removeAll { $0.id == asked.phone.id }
                phones.append(asked.phone)
                request = nil
            } else {
                asked.declined = true
                request = asked
            }
        }
        onChange?()
    }

    func remove(_ id: String) {
        locked { phones.removeAll { $0.id == id } }
        onChange?()
    }

    /// Drops a request nobody answered in time.
    func expire() {
        let lapsed = locked { () -> Bool in
            guard let asked = request, !asked.declined, Date().timeIntervalSince(asked.phone.since) >= Self.patience else { return false }
            request = nil
            return true
        }
        if lapsed { onChange?() }
    }
}
