import CryptoKit
import Foundation

public struct AppUpdateInfo: Sendable, Equatable {
    public let version: String
    public let tagName: String
    public let releaseURL: URL
    public let zipURL: URL?
    public let zipFileName: String?
    public let checksumsURL: URL?
    public let releaseNotes: String
    public let publishedAt: String?

    public init(
        version: String,
        tagName: String,
        releaseURL: URL,
        zipURL: URL? = nil,
        zipFileName: String? = nil,
        checksumsURL: URL? = nil,
        releaseNotes: String = "",
        publishedAt: String? = nil
    ) {
        self.version = version
        self.tagName = tagName
        self.releaseURL = releaseURL
        self.zipURL = zipURL
        self.zipFileName = zipFileName
        self.checksumsURL = checksumsURL
        self.releaseNotes = releaseNotes
        self.publishedAt = publishedAt
    }
}

public enum UpdateCheckResult: Sendable, Equatable {
    case upToDate(current: String)
    case updateAvailable(AppUpdateInfo)
    case failed(String)
}

public enum UpdateCheckerError: Error, LocalizedError, Sendable, Equatable {
    case untrustedURL(String)
    case invalidResponse
    case httpError(statusCode: Int)
    case invalidChecksumEncoding
    case checksumNotFound(fileName: String)

    public var errorDescription: String? {
        switch self {
        case .untrustedURL(let url):
            return "不受信任的更新地址：\(url)"
        case .invalidResponse:
            return "服务器响应无效"
        case .httpError(let statusCode):
            return "HTTP \(statusCode)"
        case .invalidChecksumEncoding:
            return "校验和文件编码无效（非 UTF-8）"
        case .checksumNotFound(let fileName):
            return "校验和文件中未找到 \(fileName) 的合法 SHA-256"
        }
    }
}

public enum AppVersionComparator {
    public static func normalize(_ raw: String) -> String {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("v") || s.hasPrefix("V") {
            s.removeFirst()
        }
        if let dash = s.firstIndex(of: "-") {
            s = String(s[..<dash])
        }
        return s
    }

    public static func components(of raw: String) -> [Int] {
        normalize(raw)
            .split(separator: ".")
            .map { Int($0) ?? 0 }
    }

    public static func isNewer(_ remote: String, than current: String) -> Bool {
        let r = components(of: remote)
        let c = components(of: current)
        let count = max(r.count, c.count)
        guard count > 0 else { return false }
        for i in 0..<count {
            let rv = i < r.count ? r[i] : 0
            let cv = i < c.count ? c[i] : 0
            if rv != cv {
                return rv > cv
            }
        }
        return false
    }
}

public struct UpdateChecker: Sendable {
    private struct GitHubReleaseResponse: Decodable {
        struct Asset: Decodable {
            let name: String
            let browserDownloadUrl: String

            enum CodingKeys: String, CodingKey {
                case name
                case browserDownloadUrl = "browser_download_url"
            }
        }

        let tagName: String
        let htmlUrl: String
        let body: String?
        let publishedAt: String?
        let draft: Bool?
        let prerelease: Bool?
        let assets: [Asset]?

        enum CodingKeys: String, CodingKey {
            case tagName = "tag_name"
            case htmlUrl = "html_url"
            case body
            case publishedAt = "published_at"
            case draft
            case prerelease
            case assets
        }
    }

    public let latestReleaseAPIURL: URL

    public init(
        latestReleaseAPIURL: URL = URL(string: "https://api.github.com/repos/gnmsss/antigravity-usage-monitor/releases/latest")!
    ) {
        self.latestReleaseAPIURL = latestReleaseAPIURL
    }

    public static let trustedDownloadHosts: Set<String> = [
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    ]

    public static func isTrustedReleaseURL(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "https",
              url.user == nil,
              url.password == nil,
              let host = url.host?.lowercased() else {
            return false
        }
        if let port = url.port, port != 443 {
            return false
        }
        return trustedDownloadHosts.contains(host)
    }

    public static func isValidSHA256Hex(_ candidate: String) -> Bool {
        let trimmed = candidate.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.utf8.count == 64 else { return false }
        return trimmed.utf8.allSatisfy { b in
            (b >= 48 && b <= 57) || (b >= 65 && b <= 70) || (b >= 97 && b <= 102)
        }
    }

    public static func decodeGitHubRelease(_ data: Data, currentVersion: String) throws -> UpdateCheckResult {
        let release = try JSONDecoder().decode(GitHubReleaseResponse.self, from: data)
        let localVersion = AppVersionComparator.normalize(currentVersion)
        if release.draft == true || release.prerelease == true {
            return .upToDate(current: localVersion)
        }
        let remoteVersion = AppVersionComparator.normalize(release.tagName)
        guard AppVersionComparator.isNewer(remoteVersion, than: localVersion) else {
            return .upToDate(current: localVersion)
        }

        guard let pageURL = URL(string: release.htmlUrl), isTrustedReleaseURL(pageURL) else {
            throw UpdateCheckerError.untrustedURL(release.htmlUrl)
        }

        let assets = release.assets ?? []
        let zipAsset = assets.first(where: {
            let lower = $0.name.lowercased()
            return lower.hasSuffix(".zip") && lower.contains("macos") && !lower.contains("rust")
        })
            ?? assets.first(where: {
                let lower = $0.name.lowercased()
                return lower.hasSuffix(".zip") && !lower.contains("plugin") && !lower.contains("rust")
            })
        let checksumAsset = assets.first(where: { $0.name == "SHA256SUMS.txt" })
            ?? zipAsset.flatMap { z in assets.first(where: { $0.name == z.name + ".sha256" }) }

        let validatedZipURL: URL?
        if let zipAsset {
            guard let url = URL(string: zipAsset.browserDownloadUrl), isTrustedReleaseURL(url) else {
                throw UpdateCheckerError.untrustedURL(zipAsset.browserDownloadUrl)
            }
            validatedZipURL = url
        } else {
            validatedZipURL = nil
        }

        let validatedChecksumsURL: URL?
        if let checksumAsset {
            guard let url = URL(string: checksumAsset.browserDownloadUrl), isTrustedReleaseURL(url) else {
                throw UpdateCheckerError.untrustedURL(checksumAsset.browserDownloadUrl)
            }
            validatedChecksumsURL = url
        } else {
            validatedChecksumsURL = nil
        }

        let info = AppUpdateInfo(
            version: remoteVersion,
            tagName: release.tagName,
            releaseURL: pageURL,
            zipURL: validatedZipURL,
            zipFileName: zipAsset?.name,
            checksumsURL: validatedChecksumsURL,
            releaseNotes: (release.body ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            publishedAt: release.publishedAt
        )
        return .updateAvailable(info)
    }

    public func checkLatestRelease(currentVersion: String) async -> UpdateCheckResult {
        var request = URLRequest(url: latestReleaseAPIURL)
        request.timeoutInterval = 15
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("AntigravityUsageMonitor/\(AppVersionComparator.normalize(currentVersion))", forHTTPHeaderField: "User-Agent")

        do {
            let (data, response) = try await URLSession.shared.data(for: request)
            guard let http = response as? HTTPURLResponse else {
                return .failed("Invalid response")
            }
            guard (200..<300).contains(http.statusCode) else {
                return .failed("HTTP \(http.statusCode)")
            }
            return try Self.decodeGitHubRelease(data, currentVersion: currentVersion)
        } catch {
            return .failed(error.localizedDescription)
        }
    }

    public static func parseSHA256(
        from checksumText: String,
        matchingFileName: String,
        requireFileNameMatch: Bool = false
    ) -> String? {
        let target = matchingFileName.trimmingCharacters(in: .whitespacesAndNewlines)
        let nonEmptyLines = checksumText
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }

        for line in nonEmptyLines {
            let parts = line.split(whereSeparator: { $0 == " " || $0 == "\t" })
            guard let rawHash = parts.first else { continue }
            let hash = String(rawHash)
            guard isValidSHA256Hex(hash) else { continue }

            if parts.count == 1 {
                if !requireFileNameMatch && nonEmptyLines.count == 1 {
                    return hash.lowercased()
                }
                continue
            }

            guard !target.isEmpty else { continue }
            let filePart = parts.dropFirst().joined(separator: " ")
                .trimmingCharacters(in: CharacterSet(charactersIn: "* "))
            if filePart == target || filePart.hasSuffix("/" + target) {
                return hash.lowercased()
            }
        }
        return nil
    }

    public static func sha256Hex(of data: Data) -> String {
        let digest = SHA256.hash(data: data)
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    public static func verifySHA256(data: Data, expectedHex: String) -> Bool {
        let normalized = expectedHex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard isValidSHA256Hex(normalized) else { return false }
        return sha256Hex(of: data) == normalized
    }

    public func fetchExpectedSHA256(from checksumsURL: URL, matchingFileName: String) async throws -> String {
        guard Self.isTrustedReleaseURL(checksumsURL) else {
            throw UpdateCheckerError.untrustedURL(checksumsURL.absoluteString)
        }
        var request = URLRequest(url: checksumsURL)
        request.timeoutInterval = 15
        request.setValue("AntigravityUsageMonitor", forHTTPHeaderField: "User-Agent")
        let (data, response) = try await URLSession.shared.data(for: request)
        guard let http = response as? HTTPURLResponse else {
            throw UpdateCheckerError.invalidResponse
        }
        guard (200..<300).contains(http.statusCode) else {
            throw UpdateCheckerError.httpError(statusCode: http.statusCode)
        }
        guard let text = String(data: data, encoding: .utf8) else {
            throw UpdateCheckerError.invalidChecksumEncoding
        }
        let requireFileNameMatch = !checksumsURL.lastPathComponent.lowercased().hasSuffix(".sha256")
        guard let parsed = Self.parseSHA256(
            from: text,
            matchingFileName: matchingFileName,
            requireFileNameMatch: requireFileNameMatch
        ) else {
            throw UpdateCheckerError.checksumNotFound(fileName: matchingFileName)
        }
        return parsed
    }

    public func downloadData(
        from url: URL,
        onProgress: (@MainActor @Sendable (Double) -> Void)? = nil
    ) async throws -> Data {
        guard Self.isTrustedReleaseURL(url) else {
            throw UpdateCheckerError.untrustedURL(url.absoluteString)
        }
        return try await withCheckedThrowingContinuation { continuation in
            let delegate = UpdateDownloadDelegate(onProgress: onProgress, continuation: continuation)
            let session = URLSession(configuration: .ephemeral, delegate: delegate, delegateQueue: nil)
            var request = URLRequest(url: url)
            request.timeoutInterval = 120
            request.setValue("AntigravityUsageMonitor", forHTTPHeaderField: "User-Agent")
            delegate.session = session
            session.downloadTask(with: request).resume()
        }
    }
}

private final class UpdateDownloadDelegate: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var finished = false
    private let onProgress: (@MainActor @Sendable (Double) -> Void)?
    private let continuation: CheckedContinuation<Data, any Error>
    var session: URLSession?

    init(
        onProgress: (@MainActor @Sendable (Double) -> Void)?,
        continuation: CheckedContinuation<Data, any Error>
    ) {
        self.onProgress = onProgress
        self.continuation = continuation
    }

    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest,
        completionHandler: @escaping (URLRequest?) -> Void
    ) {
        guard let targetURL = request.url,
              targetURL.scheme?.lowercased() == "https",
              targetURL.user == nil,
              targetURL.password == nil,
              let host = targetURL.host?.lowercased(),
              (host == "github.com" || host.hasSuffix(".githubusercontent.com")),
              (targetURL.port == nil || targetURL.port == 443) else {
            completionHandler(nil)
            finish(.failure(UpdateCheckerError.untrustedURL(request.url?.absoluteString ?? "")))
            return
        }
        completionHandler(request)
    }

    func urlSession(
        _ session: URLSession,
        downloadTask: URLSessionDownloadTask,
        didWriteData bytesWritten: Int64,
        totalBytesWritten: Int64,
        totalBytesExpectedToWrite: Int64
    ) {
        guard totalBytesExpectedToWrite > 0, totalBytesWritten >= 0, let onProgress else { return }
        let raw = Double(totalBytesWritten) / Double(totalBytesExpectedToWrite)
        let fraction = UsageFormatter.clamp01(raw)
        Task { @MainActor in
            onProgress(fraction)
        }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let http = downloadTask.response as? HTTPURLResponse else {
            finish(.failure(UpdateCheckerError.invalidResponse))
            return
        }
        guard (200..<300).contains(http.statusCode) else {
            finish(.failure(UpdateCheckerError.httpError(statusCode: http.statusCode)))
            return
        }
        do {
            let data = try Data(contentsOf: location)
            guard !data.isEmpty else {
                finish(.failure(URLError(.badServerResponse)))
                return
            }
            finish(.success(data))
        } catch {
            finish(.failure(error))
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: (any Error)?) {
        if let error {
            finish(.failure(error))
        } else {
            finish(.failure(UpdateCheckerError.invalidResponse))
        }
    }

    private func finish(_ result: Result<Data, any Error>) {
        lock.lock()
        let isFirst = !finished
        if isFirst { finished = true }
        lock.unlock()
        guard isFirst else { return }
        session?.finishTasksAndInvalidate()
        continuation.resume(with: result)
    }
}
