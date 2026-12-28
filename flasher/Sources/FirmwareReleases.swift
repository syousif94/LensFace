import Foundation

/// Firmware published as GitHub releases of the Lensed Face repository: any release tagged
/// `v<version>` with the whole-flash image `lensed-face-full.bin` attached.
enum FirmwareReleases {
    static let repository = "syousif94/lensed-face"
    static let listURL = URL(string: "https://api.github.com/repos/\(repository)/releases?per_page=30")!
    static let fileName = "lensed-face-full.bin"
    /// Downloads are only taken from the repository's own release files.
    static let downloadPrefix = "https://github.com/\(repository)/releases/download/"

    struct Release: Hashable, Identifiable {
        var version: String
        var url: URL
        var size: Int
        var published: Date?

        var id: String { version }
    }

    /// The firmware releases in GitHub's release list, newest version first.
    /// Drafts, pre-releases and files from anywhere else are left out.
    static func parse(_ json: Data) -> [Release] {
        guard let list = try? JSONSerialization.jsonObject(with: json) as? [[String: Any]] else { return [] }
        let dates = ISO8601DateFormatter()
        var releases: [Release] = []
        for entry in list where entry["draft"] as? Bool != true && entry["prerelease"] as? Bool != true {
            guard let version = (entry["tag_name"] as? String).flatMap(version(ofTag:)),
                  !releases.contains(where: { $0.version == version }) else { continue }
            for asset in entry["assets"] as? [[String: Any]] ?? [] {
                guard asset["name"] as? String == fileName,
                      let link = asset["browser_download_url"] as? String, link.hasPrefix(downloadPrefix), let url = URL(string: link),
                      let size = asset["size"] as? Int, size > 0 else { continue }
                releases.append(Release(version: version, url: url, size: size, published: (entry["published_at"] as? String).flatMap(dates.date)))
                break
            }
        }
        return releases.sorted { isVersion($0.version, newerThan: $1.version) }
    }

    /// "0.2.0" from "v0.2.0"; nil for any other tag, such as the flasher's own releases.
    static func version(ofTag tag: String) -> String? {
        guard tag.hasPrefix("v") else { return nil }
        let version = String(tag.dropFirst())
        let parts = version.split(separator: ".", omittingEmptySubsequences: false)
        return parts.count == 3 && parts.allSatisfy({ !$0.isEmpty && $0.allSatisfy(\.isNumber) }) ? version : nil
    }

    static func isVersion(_ a: String, newerThan b: String) -> Bool {
        a.compare(b, options: .numeric) == .orderedDescending
    }

    /// Where a downloaded release is kept, so it is fetched once.
    static func cachedFile(for release: Release) -> URL {
        let folder = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("LensedFaceFlasher", isDirectory: true)
        return folder.appendingPathComponent("lensed-face-full-\(release.version).bin")
    }

    static func isDownloaded(_ release: Release) -> Bool {
        let size = (try? FileManager.default.attributesOfItem(atPath: cachedFile(for: release).path))?[.size] as? Int
        return size == release.size
    }
}
