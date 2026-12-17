import Darwin
import Foundation
import XCTest
@testable import UsageCore

final class FormattingTests: XCTestCase {
    func testBilingualCountdownAndRelativeAge() {
        // Default (Chinese) backward compatibility
        XCTAssertEqual(UsageFormatter.countdown(3 * 86400 + 4 * 3600 + 120), "3天 4小时")
        XCTAssertEqual(UsageFormatter.countdown(2 * 3600 + 34 * 60), "2小时 34分")
        XCTAssertEqual(UsageFormatter.countdown(15 * 60), "15分钟")
        XCTAssertEqual(UsageFormatter.countdown(30), "即将重置")

        // English
        XCTAssertEqual(UsageFormatter.countdown(3 * 86400 + 4 * 3600 + 120, zh: false), "3d 4h")
        XCTAssertEqual(UsageFormatter.countdown(2 * 3600 + 34 * 60, zh: false), "2h 34m")
        XCTAssertEqual(UsageFormatter.countdown(15 * 60, zh: false), "15m")
        XCTAssertEqual(UsageFormatter.countdown(30, zh: false), "resetting")

        // Relative age (Chinese default + English)
        XCTAssertEqual(UsageFormatter.relativeAge(12), "刚刚")
        XCTAssertEqual(UsageFormatter.relativeAge(5 * 60), "5 分钟前")
        XCTAssertEqual(UsageFormatter.relativeAge(2 * 3600), "2 小时前")
        XCTAssertEqual(UsageFormatter.relativeAge(3 * 86400), "3 天前")

        XCTAssertEqual(UsageFormatter.relativeAge(12, zh: false), "just now")
        XCTAssertEqual(UsageFormatter.relativeAge(5 * 60, zh: false), "5m ago")
        XCTAssertEqual(UsageFormatter.relativeAge(2 * 3600, zh: false), "2h ago")
        XCTAssertEqual(UsageFormatter.relativeAge(3 * 86400, zh: false), "3d ago")
    }

    func testNumericSafetyAgainstNaNInfinityAndOverflow() {
        XCTAssertEqual(UsageFormatter.clamp01(.nan), 0.0)
        XCTAssertEqual(UsageFormatter.clamp01(.infinity), 0.0)
        XCTAssertEqual(UsageFormatter.clamp01(-.infinity), 0.0)
        XCTAssertEqual(UsageFormatter.clamp01(-0.5), 0.0)
        XCTAssertEqual(UsageFormatter.clamp01(1.5), 1.0)
        XCTAssertEqual(UsageFormatter.clamp01(0.42), 0.42)

        XCTAssertEqual(UsageFormatter.percentage(.nan), "0%")
        XCTAssertEqual(UsageFormatter.percentage(.infinity), "0%")
        XCTAssertEqual(UsageFormatter.percentage(-.infinity), "0%")
        XCTAssertEqual(UsageFormatter.percentageOneDecimal(.nan), "0.0%")
        XCTAssertEqual(UsageFormatter.percentageOneDecimal(.infinity), "0.0%")

        XCTAssertEqual(UsageFormatter.countdown(.nan), "即将重置")
        XCTAssertEqual(UsageFormatter.countdown(.nan, zh: false), "resetting")
        XCTAssertEqual(UsageFormatter.countdown(.infinity, zh: false), "resetting")
        XCTAssertEqual(UsageFormatter.countdown(-.infinity, zh: false), "resetting")
        XCTAssertFalse(UsageFormatter.countdown(1e30, zh: false).isEmpty)

        XCTAssertEqual(UsageFormatter.relativeAge(.nan), "刚刚")
        XCTAssertEqual(UsageFormatter.relativeAge(.nan, zh: false), "just now")
        XCTAssertEqual(UsageFormatter.relativeAge(.infinity, zh: false), "just now")
        XCTAssertFalse(UsageFormatter.relativeAge(1e30, zh: false).isEmpty)

        XCTAssertEqual(UsageFormatter.money(.nan, currency: .usd, ratePerUSD: 1.0), "$0.00")
        XCTAssertEqual(UsageFormatter.money(.infinity, currency: .cny, ratePerUSD: 7.2), "¥0.00")
        XCTAssertEqual(UsageFormatter.money(10, currency: .cny, ratePerUSD: .nan), "¥72.00")
        XCTAssertEqual(UsageFormatter.moneyCompact(.nan, currency: .usd, ratePerUSD: 1.0), "$0.00")

        let nanApportioned = UsageFormatter.apportionedMoney(
            totalUSD: .nan,
            partsUSD: [.nan, 1.0],
            currency: .usd,
            ratePerUSD: 1.0
        )
        XCTAssertEqual(nanApportioned, ["$0.00", "$0.00"])

        let hugeApportioned = UsageFormatter.apportionedMoney(
            totalUSD: 1e30,
            partsUSD: [1.0, 2.0],
            currency: .usd,
            ratePerUSD: 1.0
        )
        XCTAssertEqual(hugeApportioned.count, 2)

        XCTAssertFalse(UsageFormatter.compactTokens(Int.min).isEmpty)
    }

    func testFXRatesFiltersInvalidRates() throws {
        let payload = Data(#"{"base":"USD","rates":{"CNY":7.21,"ZERO":0,"NEG":-1.5,"EUR":0.92}}"#.utf8)
        let rates = try FXRates.perUSD(fromFrankfurter: payload)
        XCTAssertEqual(rates["USD"], 1.0)
        XCTAssertEqual(rates["CNY"], 7.21)
        XCTAssertEqual(rates["EUR"], 0.92)
        XCTAssertNil(rates["ZERO"])
        XCTAssertNil(rates["NEG"])
    }

    func testUpdateCheckerTrustedHostsAndStrictSHA256() async throws {
        let validJSON = """
        {
          "tag_name": "v0.2.0",
          "html_url": "https://github.com/cassianpan/antigravity-usage-monitor/releases/tag/v0.2.0",
          "body": "Notes",
          "assets": [
            {"name": "AntigravityUsageMonitor-Rust-v0.2.0-macOS-arm64.zip", "browser_download_url": "https://objects.githubusercontent.com/rust-app.zip"},
            {"name": "AntigravityUsageMonitor-0.2.0-macOS-arm64.zip", "browser_download_url": "https://objects.githubusercontent.com/app.zip"},
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://release-assets.githubusercontent.com/SHA256SUMS.txt"}
          ]
        }
        """
        let decoded = try UpdateChecker.decodeGitHubRelease(Data(validJSON.utf8), currentVersion: "0.1.9")
        guard case .updateAvailable(let info) = decoded else {
            return XCTFail("Expected updateAvailable")
        }
        XCTAssertEqual(info.version, "0.2.0")
        XCTAssertEqual(info.zipURL?.host, "objects.githubusercontent.com")
        XCTAssertEqual(info.checksumsURL?.host, "release-assets.githubusercontent.com")

        // Reject HTTP and untrusted hosts
        let httpJSON = validJSON.replacingOccurrences(of: "https://objects.githubusercontent.com", with: "http://github.com")
        XCTAssertThrowsError(try UpdateChecker.decodeGitHubRelease(Data(httpJSON.utf8), currentVersion: "0.1.9"))

        let evilHostJSON = validJSON.replacingOccurrences(of: "https://objects.githubusercontent.com", with: "https://evil.example.com")
        XCTAssertThrowsError(try UpdateChecker.decodeGitHubRelease(Data(evilHostJSON.utf8), currentVersion: "0.1.9"))

        let evilReleaseURL = validJSON.replacingOccurrences(of: "https://github.com", with: "https://github.com.evil.tld")
        XCTAssertThrowsError(try UpdateChecker.decodeGitHubRelease(Data(evilReleaseURL.utf8), currentVersion: "0.1.9"))

        let evilChecksumsURL = validJSON.replacingOccurrences(of: "https://release-assets.githubusercontent.com", with: "https://evil.example.com")
        XCTAssertThrowsError(try UpdateChecker.decodeGitHubRelease(Data(evilChecksumsURL.utf8), currentVersion: "0.1.9"))

        // Strict SHA-256 parsing
        let validHex = String(repeating: "a1b2c3d4", count: 8)
        let badHex = String(repeating: "g", count: 64)
        let shortHex = String(repeating: "a", count: 63)

        XCTAssertNil(UpdateChecker.parseSHA256(from: "\(badHex)  app.zip", matchingFileName: "app.zip", requireFileNameMatch: true))
        XCTAssertNil(UpdateChecker.parseSHA256(from: "\(shortHex)  app.zip", matchingFileName: "app.zip", requireFileNameMatch: true))

        // SHA256SUMS.txt (requireFileNameMatch: true) must reject bare hash without filename
        XCTAssertNil(UpdateChecker.parseSHA256(from: validHex, matchingFileName: "app.zip", requireFileNameMatch: true))
        // Multi-line file with a stray bare hash must also reject even when requireFileNameMatch is false
        XCTAssertNil(UpdateChecker.parseSHA256(from: "\(validHex)\n\(validHex)  other.zip", matchingFileName: "app.zip", requireFileNameMatch: false))
        // Single-line bare hash allowed only for dedicated .sha256 file (requireFileNameMatch: false)
        XCTAssertEqual(UpdateChecker.parseSHA256(from: validHex, matchingFileName: "app.zip", requireFileNameMatch: false), validHex)
        // Exact filename match in SHA256SUMS.txt succeeds
        XCTAssertEqual(
            UpdateChecker.parseSHA256(from: "\(validHex.uppercased())  *dist/app.zip", matchingFileName: "app.zip", requireFileNameMatch: true),
            validHex
        )

        // verifySHA256 rejects invalid hex
        XCTAssertFalse(UpdateChecker.verifySHA256(data: Data("abc".utf8), expectedHex: badHex))

        // fetchExpectedSHA256 and downloadData reject untrusted URLs (fail-closed)
        let checker = UpdateChecker()
        let untrustedURL = URL(string: "https://example.com/SHA256SUMS.txt")!
        do {
            _ = try await checker.fetchExpectedSHA256(from: untrustedURL, matchingFileName: "app.zip")
            XCTFail("Expected fetchExpectedSHA256 to throw for untrusted URL")
        } catch let err as UpdateCheckerError {
            XCTAssertEqual(err, .untrustedURL(untrustedURL.absoluteString))
        }

        do {
            _ = try await checker.downloadData(from: untrustedURL)
            XCTFail("Expected downloadData to throw for untrusted URL")
        } catch let err as UpdateCheckerError {
            XCTAssertEqual(err, .untrustedURL(untrustedURL.absoluteString))
        }
    }

    func testActiveSyncProcessRegistryAtomicTakeWatchdogFD() {
        var pipeFDs: [Int32] = [-1, -1]
        XCTAssertEqual(pipe(&pipeFDs), 0)
        defer { _ = close(pipeFDs[0]) }

        let fakePID: Int32 = -999_123
        ActiveSyncProcessRegistry.shared.register(wrapperPID: fakePID, agyPGID: nil, watchdogWriteFD: pipeFDs[1])
        let first = ActiveSyncProcessRegistry.shared.takeWatchdogFD(for: fakePID)
        let second = ActiveSyncProcessRegistry.shared.takeWatchdogFD(for: fakePID)
        XCTAssertEqual(first, pipeFDs[1])
        XCTAssertNil(second)
        if let first {
            _ = close(first)
        }
        ActiveSyncProcessRegistry.shared.unregister(wrapperPID: fakePID)
    }

    func testPosixSpawnHandlesDup2MapFDCollisions() throws {
        var pipeA: [Int32] = [-1, -1]
        var pipeB: [Int32] = [-1, -1]
        XCTAssertEqual(pipe(&pipeA), 0)
        XCTAssertEqual(pipe(&pipeB), 0)
        defer {
            _ = close(pipeA[0])
            _ = close(pipeA[1])
            _ = close(pipeB[0])
            _ = close(pipeB[1])
        }

        // Force a genuine collision: target of mapping #1 equals source of mapping #2!
        // Mapping 1: pipeA[1] -> pipeB[1] (clobbers pipeB[1] in child!)
        // Mapping 2: pipeB[1] -> pipeA[1] (must still receive original pipeB[1]!)
        let fdA = pipeA[1]
        let fdB = pipeB[1]
        let pid = try PosixSpawn.spawn(
            PosixSpawn.Options(
                executable: "/bin/sh",
                arguments: ["-c", "printf 'FROM_A' >&\(fdB); printf 'FROM_B' >&\(fdA)"],
                dup2Map: [
                    (fdA, fdB),
                    (fdB, fdA),
                ],
                setProcessGroup: true,
                closeOnExecDefault: true
            )
        )

        // Close parent write ends so read() reaches EOF once child exits.
        _ = close(pipeA[1]); pipeA[1] = -1
        _ = close(pipeB[1]); pipeB[1] = -1

        var st: Int32 = 0
        XCTAssertEqual(waitpid(pid, &st, 0), pid)

        var bufA = [UInt8](repeating: 0, count: 32)
        let nA = read(pipeA[0], &bufA, bufA.count)
        let strA = String(decoding: bufA[0..<max(0, nA)], as: UTF8.self)

        var bufB = [UInt8](repeating: 0, count: 32)
        let nB = read(pipeB[0], &bufB, bufB.count)
        let strB = String(decoding: bufB[0..<max(0, nB)], as: UTF8.self)

        XCTAssertEqual(strA, "FROM_A")
        XCTAssertEqual(strB, "FROM_B")
    }

    func testSilentCLISyncerExitsPromptlyOnTaskCancellation() async throws {
        let fm = FileManager.default
        let tmp = fm.temporaryDirectory.appendingPathComponent("aum-sync-cancel-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: tmp, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: tmp) }

        let mockAgy = tmp.appendingPathComponent("mock-slow-agy.sh")
        try "#!/bin/sh\nsleep 30\n".write(to: mockAgy, atomically: true, encoding: .utf8)
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: mockAgy.path)

        let syncer = SilentCLISyncer(
            snapshotURL: tmp.appendingPathComponent("snapshot.json"),
            wrapperExecutableURL: nil
        )

        let start = Date()
        let task = Task {
            await syncer.sync(timeoutSeconds: 12.0, agyBinaryOverride: mockAgy)
        }
        try await Task.sleep(for: .milliseconds(250))
        task.cancel()
        let result = await task.value
        let elapsed = Date().timeIntervalSince(start)

        XCTAssertLessThan(elapsed, 2.5, "Cancelled sync must exit promptly without busy-waiting until timeout")
        if case .failed = result {
            // expected
        } else {
            XCTFail("Expected .failed on cancellation, got \(result)")
        }
    }
}
