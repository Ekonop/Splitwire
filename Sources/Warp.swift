import Foundation

/// Drives the Cloudflare WARP client through warp-cli.
///
/// On the network this was built on, WARP's default endpoints (162.159.192.0/24 ... and
/// engage.cloudflareclient.com) are blocked by IP over UDP and TCP, so WARP sits at
/// "Connecting" forever. Some addresses in 188.114.96.0/22 are not blocked, and WARP
/// connects over WireGuard when forced to one of them with `warp-cli tunnel endpoint set`.
/// (MASQUE did not connect there.) `findEndpoint` tries candidates until one connects.
enum Warp {
    static let cli = ["/usr/local/bin/warp-cli", "/opt/homebrew/bin/warp-cli"]
        .first { FileManager.default.isExecutableFile(atPath: $0) }

    static var installed: Bool { cli != nil }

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

    static func connect() { cmd(["connect"]) }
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
    static func findEndpoint(maxTries: Int = 16, progress: (Int, String) -> Void) -> String? {
        cmd(["tunnel", "protocol", "set", "WireGuard"])
        for (i, ep) in candidates.prefix(maxTries).enumerated() {
            progress(i + 1, ep)
            cmd(["disconnect"])
            cmd(["tunnel", "endpoint", "set", ep])
            cmd(["connect"])
            if waitConnected(14) {
                Log.write("WARP connected via \(ep)")
                return ep
            }
            Log.write("WARP endpoint \(ep) did not connect")
        }
        cmd(["disconnect"])
        cmd(["tunnel", "endpoint", "reset"])
        return nil
    }
}
