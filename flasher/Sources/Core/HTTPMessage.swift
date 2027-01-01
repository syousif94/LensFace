import Foundation

/// One HTTP/1.1 request as the watch sends it: a request line, headers, and a body whose length
/// is given by Content-Length. Nothing more of HTTP is needed, so nothing more is read.
struct HTTPRequest: Equatable {
    var method: String
    var path: String
    var query: [String: String] = [:]
    /// Header names in lower case.
    var headers: [String: String] = [:]
    var body = Data()

    enum Parsed: Equatable {
        /// More bytes are needed.
        case incomplete
        case invalid(String)
        case complete(HTTPRequest)
    }

    static let headerLimit = 16 * 1024
    static let bodyLimit = 256 * 1024

    static func parse(_ received: Data) -> Parsed {
        let data = Data(received)
        guard let end = data.range(of: Data("\r\n\r\n".utf8)) else {
            return data.count > headerLimit ? .invalid("The request's headers are too long") : .incomplete
        }
        guard end.lowerBound <= headerLimit, let head = String(data: data[..<end.lowerBound], encoding: .utf8) else {
            return .invalid("The request's headers cannot be read")
        }
        var lines = head.components(separatedBy: "\r\n")
        let start = lines.removeFirst().split(separator: " ", omittingEmptySubsequences: true)
        guard start.count == 3, start[2].hasPrefix("HTTP/1."), start[1].hasPrefix("/") else {
            return .invalid("Not an HTTP/1.1 request")
        }
        var request = HTTPRequest(method: start[0].uppercased(), path: "")
        let target = start[1].split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)
        request.path = target[0].removingPercentEncoding ?? String(target[0])
        if target.count == 2 { request.query = values(ofQuery: String(target[1])) }
        for line in lines where !line.isEmpty {
            guard let colon = line.firstIndex(of: ":") else { return .invalid("A header has no name") }
            request.headers[line[..<colon].lowercased()] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        guard request.headers["transfer-encoding"] == nil else { return .invalid("Chunked requests are not supported") }
        var length = 0
        if let stated = request.headers["content-length"] {
            guard let number = Int(stated), number >= 0 else { return .invalid("Content-Length is not a number") }
            guard number <= bodyLimit else { return .invalid("The request is too large") }
            length = number
        }
        let body = data[end.upperBound...]
        guard body.count >= length else { return .incomplete }
        request.body = Data(body.prefix(length))
        return .complete(request)
    }

    /// "a=1&b=two%20words" as a dictionary.
    static func values(ofQuery query: String) -> [String: String] {
        var values: [String: String] = [:]
        for pair in query.split(separator: "&") {
            let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            func decoded(_ text: Substring) -> String {
                let spaced = text.replacingOccurrences(of: "+", with: " ")
                return spaced.removingPercentEncoding ?? spaced
            }
            values[decoded(parts[0])] = parts.count == 2 ? decoded(parts[1]) : ""
        }
        return values
    }

    /// The token of `Authorization: Bearer <token>`.
    var bearerToken: String? {
        guard let header = headers["authorization"], header.lowercased().hasPrefix("bearer ") else { return nil }
        let token = header.dropFirst("bearer ".count).trimmingCharacters(in: .whitespaces)
        return token.isEmpty ? nil : token
    }
}

/// A JSON answer. Every connection carries one request, so it always closes.
struct HTTPResponse {
    var status: Int
    var body: Data

    init(status: Int = 200, json: [String: Any]) {
        self.status = status
        body = (try? JSONSerialization.data(withJSONObject: json)) ?? Data("{}".utf8)
    }

    static func failure(_ status: Int, _ message: String) -> HTTPResponse {
        HTTPResponse(status: status, json: ["error": message])
    }

    var json: [String: Any] { (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:] }

    func serialized() -> Data {
        let reasons = [200: "OK", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 405: "Method Not Allowed"]
        let head = "HTTP/1.1 \(status) \(reasons[status] ?? "Error")\r\nContent-Type: application/json\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n"
        return Data(head.utf8) + body
    }
}
