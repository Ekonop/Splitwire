import Foundation

/// Drives the Cloudflare WARP client through warp-cli.
///
/// On the network this was built on, WARP's default endpoints (162.159.192.0/24 ... and
/// engage.cloudflareclient.com) are blocked by IP over UDP and TCP, so WARP sits at
/// "Connecting" forever. Some addresses in 188.114.96.0/22 are not blocked, and WARP
/// connects over WireGuard when forced to one of them with `warp-cli tunnel endpoint set`.
/// (MASQUE did not connect there.) `findEndpoint` tries candidates until one connects.
enum Warp {
    /// Looked up each time: WARP can be installed (from the panel) while Splitwire runs.
    static var cli: String? {
        ["/usr/local/bin/warp-cli", "/opt/homebrew/bin/warp-cli"].first { FileManager.default.isExecutableFile(atPath: $0) }
    }

    static var installed: Bool { cli != nil }

    /// Cloudflare's direct link to the current WARP release for macOS (a .pkg).
    static let downloadURL = URL(string: "https://downloads.cloudflareclient.com/v1/download/macos/ga")!
    /// The signer `pkgutil --check-signature` prints for Cloudflare's package (team ID included).
    static let pkgSigner = "Developer ID Installer: Cloudflare Inc. (68WVV388M8)"
    /// The package at `path` has a valid Developer ID signature from Cloudflare's team.
    static func signedByCloudflare(pkg path: String) -> Bool {
        let sig = run("/usr/sbin/pkgutil", ["--check-signature", path])
        let ok = sig.status == 0
            && sig.out.contains("Status: signed by a developer certificate issued by Apple")
            && sig.out.contains(pkgSigner)
        if !ok { Log.write("WARP download: not a package signed by Cloudflare (pkgutil: \(sig.out.prefix(300)))") }
        return ok
    }

    /// Where "Get Cloudflare WARP" keeps the installer it downloaded.
    static var cachedInstaller: URL {
        let fm = FileManager.default
        return (fm.urls(for: .cachesDirectory, in: .userDomainMask).first ?? fm.temporaryDirectory)
            .appendingPathComponent(Bundle.main.bundleIdentifier ?? "io.github.arpanz.splitwire", isDirectory: true)
            .appendingPathComponent("Cloudflare_WARP.pkg")
    }

    /// Where to get it by hand when the download fails.
    static let pageURL = URL(string: "https://one.one.one.one/")!

    /// Known-good first (worked here on 2026-11-30), then other WireGuard ports Cloudflare serves.
    static let candidates: [String] = {
        var list = ["188.114.97.1:854", "188.114.98.1:500"]
        let ips = ["188.114.97.1", "188.114.98.1", "188.114.99.1", "188.114.96.1"]
        let ports = [854, 500, 2408, 1701, 4500, 880, 894, 908, 939, 987, 1018, 1074, 2371, 3138, 4177, 5279, 7103, 8742]
        for port in ports { for ip in ips where !list.contains("\(ip):\(port)") { list.append("\(ip):\(port)") } }
        return list
    }()

    @discardableResult
    static func cmd(_ args: [String]) -> (status: Int32, out: String) {
        guard let cli else { return (-1, "warp-cli not found") }
        return run(cli, args)
    }

    /// "Connected", "Disconnected", "Connecting", ... (nil if warp-cli is missing or not answering).
    static func status() -> String? {
        let r = cmd(["-j", "status"])
        guard r.status == 0, let data = r.out.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return obj["status"] as? String
    }

    static func endpointOverride() -> String? {
        for line in cmd(["settings"]).out.split(separator: "\n") where line.contains("Override WARP endpoint:") {
            return line.components(separatedBy: "Override WARP endpoint:").last?.trimmingCharacters(in: .whitespaces)
        }
        return nil
    }

    enum Failure: Error {
        /// No candidate connected.
        case noEndpoint
        /// warp-cli refused (for example WARP isn't set up yet); its own words.
        case cli(String)

        var message: String {
            switch self {
            case .noEndpoint:
                return "No endpoint got through. The network seems to block WARP by address; Show Log lists the ones tried."
            case .cli(let why):
                return "WARP said: \(why) If you haven't yet, open the Cloudflare WARP app once and accept its terms. If its setup can't reach Cloudflare on this network, do that once on your phone's hotspot."
            }
        }
    }

    /// Asks WARP to connect. nil if it accepted, else the message for the user.
    static func connect() -> String? {
        let r = cmd(["connect"])
        guard r.status != 0 else { return nil }
        return refused(r.out).message
    }

    private static func refused(_ out: String) -> Failure {
        var why = out.trimmingCharacters(in: .whitespacesAndNewlines)
        if why.isEmpty { why = "warp-cli connect failed." }
        if !why.hasSuffix(".") { why += "." }
        Log.write("warp-cli connect failed: \(why)")
        return .cli(why)
    }
    static func disconnect() { cmd(["disconnect"]) }

    /// Waits up to `seconds` for "Connected".
    static func waitConnected(_ seconds: Int) -> Bool {
        for _ in 0..<(seconds * 2) {
            usleep(500_000)
            if status() == "Connected" { return true }
        }
        return false
    }

    /// Tries each candidate endpoint over WireGuard until WARP connects. Leaves WARP connected
    /// on the winner. If none works, removes the override and disconnects.
    /// `progress` is called (on the calling thread) before each attempt. Runs for minutes at worst.
    static func findEndpoint(maxTries: Int = 16, progress: (Int, String) -> Void) -> Result<String, Failure> {
        cmd(["tunnel", "protocol", "set", "WireGuard"])
        var outcome = Result<String, Failure>.failure(.noEndpoint)
        for (i, ep) in candidates.prefix(maxTries).enumerated() {
            progress(i + 1, ep)
            cmd(["disconnect"])
            cmd(["tunnel", "endpoint", "set", ep])
            let r = cmd(["connect"])
            if r.status != 0 {
                // WARP itself refused (not set up, or another problem): no endpoint will help.
                outcome = .failure(refused(r.out))
                break
            }
            if waitConnected(14) {
                Log.write("WARP connected via \(ep)")
                return .success(ep)
            }
            Log.write("WARP endpoint \(ep) did not connect")
        }
        cmd(["disconnect"])
        cmd(["tunnel", "endpoint", "reset"])
        return outcome
    }
}
