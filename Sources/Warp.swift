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

    // MARK: The registration's key
    //
    // A WARP registration made while MASQUE was the default (new installs since late 2025) holds
    // an ECDSA P-256 key, which only MASQUE uses. Set to WireGuard, such a WARP still dials MASQUE,
    // and on a network that only lets WireGuard through it never connects (seen 2026-12-01 on
    // Windows, WARP 2026.9.3927). `warp-cli tunnel rotate-keys` with the protocol on WireGuard gets
    // it a WireGuard (Curve25519) key, but that needs Cloudflare's API, which such networks often block.

    enum KeyKind: Equatable {
        /// 32-byte Curve25519 key, printed as 64 hex digits.
        case wireGuard
        /// DER-encoded ECDSA P-256 public key ("3059301306072a8648ce3d0201…").
        case masque
    }

    /// The kind of the "Public key:" in `warp-cli registration show`; nil when missing or unfamiliar.
    static func keyKind(in out: String) -> KeyKind? {
        guard let line = out.components(separatedBy: .newlines).first(where: { $0.lowercased().contains("public key:") }),
              let range = line.range(of: "public key:", options: .caseInsensitive) else { return nil }
        let key = line[range.upperBound...].trimmingCharacters(in: .whitespaces)
        guard !key.isEmpty, key.allSatisfy({ $0.isASCII && $0.isHexDigit }) else { return nil }
        if key.count == 64 { return .wireGuard }
        // Only an exact P-256 key counts as MASQUE: that verdict disconnects and re-keys WARP, so
        // an unfamiliar format must not trigger it.
        if key.count == 182, key.lowercased().hasPrefix("3059301306072a8648ce3d020106082a8648ce3d030107034200") { return .masque }
        return nil
    }

    static func keyKind() -> KeyKind? {
        let r = cmd(["registration", "show"])
        return r.status == 0 ? keyKind(in: r.out) : nil
    }

    /// The "WARP tunnel protocol:" of `warp-cli settings`: "WireGuard", "MASQUE".
    static var protocolName: String? {
        for line in cmd(["settings"]).out.components(separatedBy: .newlines) where line.contains("WARP tunnel protocol:") {
            let value = line.components(separatedBy: "WARP tunnel protocol:").last?.trimmingCharacters(in: .whitespaces) ?? ""
            return value.isEmpty ? nil : value
        }
        return nil
    }

    /// True if `warp-cli settings` says the tunnel protocol is WireGuard.
    static var protocolIsWireGuard: Bool {
        protocolName?.caseInsensitiveCompare("WireGuard") == .orderedSame
    }

    static func noKeyMessage(_ why: String) -> String {
        "WARP's key only works with MASQUE, and WARP couldn't get a WireGuard key (\(why)). Join another network once (your phone's hotspot) and turn WARP off and on in Splitwire there: it gets the key, and WARP can then use WireGuard here."
    }

    /// Makes sure WARP has a WireGuard key, re-keying (protocol set to WireGuard first) if it has
    /// a MASQUE one. nil when there was nothing to do (no MASQUE key, the key can't be read, or
    /// WARP refused WireGuard, as on a managed profile) or it re-keyed; else the message for the
    /// user. Leaves WARP disconnected when it re-keys. Only ever called when WARP is (about to be)
    /// set to WireGuard, where a MASQUE key is the broken state.
    static func ensureWireGuardKey(progress: (String) -> Void) -> String? {
        guard keyKind() == .masque else { return nil }
        Log.write("WARP's key is for MASQUE; getting a WireGuard key")
        progress("Getting WARP a WireGuard key…")
        cmd(["disconnect"])
        let set = cmd(["tunnel", "protocol", "set", "WireGuard"])
        if set.status != 0 { Log.write("warp-cli tunnel protocol set WireGuard failed: \(set.out.trimmingCharacters(in: .whitespacesAndNewlines))") }
        guard protocolIsWireGuard else {
            Log.write("WARP did not switch to WireGuard; not re-keying")
            return nil
        }
        // Its exit status isn't trusted: the key itself says whether it worked (read a few
        // times, in case the new key takes a moment to show).
        let r = cmd(["tunnel", "rotate-keys"])
        var kind = keyKind()
        for _ in 0..<4 where kind == .masque {
            usleep(500_000)
            kind = keyKind()
        }
        if kind != .masque {
            Log.write("WARP re-keyed; its key now reads \(kind.map { "\($0)" } ?? "unknown")")
            return nil
        }
        var why = r.out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if why.hasPrefix("Error:") { why = String(why.dropFirst(6)) }
        why = why.trimmingCharacters(in: .whitespaces)
        while why.hasSuffix(".") { why.removeLast() }
        if r.status == 0 || why.isEmpty { why = r.status == 0 ? "WARP kept its MASQUE key" : "warp-cli exit status \(r.status)" }
        if why.count > 120 { why = why.prefix(117) + "…" }
        Log.write("WARP could not get a WireGuard key: \(r.out.trimmingCharacters(in: .whitespacesAndNewlines)) (exit \(r.status))")
        return noKeyMessage(why)
    }

    // MARK: The WireGuard key at setup
    //
    // Re-keying needs Cloudflare's API, which a network that blocks WARP often blocks too. A fresh
    // WARP is registered on a network that reaches Cloudflare (registration needs the API as
    // well), so the first time Splitwire sees it connected is the moment to get it a WireGuard
    // key: later, on the blocked network, it would need another trip to a hotspot.
    //
    // Only for a free WARP whose protocol is still Cloudflare's default (not one the user chose
    // with warp-cli, nor a Zero Trust one), at most `setupTries` times per registration. The
    // protocol has to stay WireGuard afterwards: on MASQUE, WARP replaces the key with a P-256
    // one by itself (seen 2026-12-01: a 64-hex key became `3059…` after `protocol reset` +
    // connect). If WireGuard then can't connect where MASQUE did, the controller puts MASQUE
    // back (`undoSetupRekey`).

    private static let setupTries = 3
    /// Device ID -> tries so far; `settled` once done for good.
    private static let keyedDefaultsKey = "warpKeyedRegistrations"
    private static let settled = 1_000

    /// The "Device ID:" of `warp-cli registration show`.
    static func deviceID(in out: String) -> String? {
        guard let line = out.components(separatedBy: .newlines).first(where: { $0.lowercased().contains("device id:") }),
              let range = line.range(of: "device id:", options: .caseInsensitive) else { return nil }
        let id = line[range.upperBound...].trimmingCharacters(in: .whitespaces)
        return id.isEmpty ? nil : id
    }

    /// `warp-cli registration show` says "Account type: Free".
    static func isFreeAccount(_ out: String) -> Bool {
        out.components(separatedBy: .newlines).contains { line in
            guard let r = line.range(of: "account type:", options: .caseInsensitive) else { return false }
            return line[r.upperBound...].trimmingCharacters(in: .whitespaces).caseInsensitiveCompare("free") == .orderedSame
        }
    }

    /// The protocol line of `warp-cli settings` shows a value someone chose ("(user set)",
    /// "(consumer overrides)"), not Cloudflare's default.
    static func protocolChosen(_ settings: String) -> Bool {
        guard let line = settings.components(separatedBy: .newlines).first(where: { $0.contains("WARP tunnel protocol:") }) else { return false }
        let l = line.trimmingCharacters(in: .whitespaces).lowercased()
        return l.hasPrefix("(user set)") || l.hasPrefix("(consumer overrides)")
    }

    private static func keyedTries(_ id: String) -> Int {
        (UserDefaults.standard.dictionary(forKey: keyedDefaultsKey) as? [String: Int])?[id] ?? 0
    }

    private static func setKeyedTries(_ id: String, _ n: Int) {
        var all = (UserDefaults.standard.dictionary(forKey: keyedDefaultsKey) as? [String: Int]) ?? [:]
        all[id] = n
        UserDefaults.standard.set(all, forKey: keyedDefaultsKey)
    }

    /// With WARP connected: the device ID if this is a free WARP on Cloudflare's default
    /// protocol with a MASQUE key, and Splitwire may still try to get it a WireGuard key. nil
    /// otherwise (also when it can't tell).
    static func setupRekeyNeeded() -> String? {
        let r = cmd(["registration", "show"])
        guard r.status == 0, isFreeAccount(r.out), keyKind(in: r.out) == .masque, let id = deviceID(in: r.out) else { return nil }
        let settings = cmd(["settings"]).out
        if protocolChosen(settings), !protocolIsWireGuard { return nil } // MASQUE chosen on purpose: leave it
        return keyedTries(id) < setupTries ? id : nil
    }

    /// Gets the registration `id` a WireGuard key now (protocol set to WireGuard). The protocol it
    /// had if it re-keyed, for `undoSetupRekey`; nil if not, and then the protocol is as it was.
    /// Leaves WARP disconnected (unless there was nothing to do).
    static func setupRekey(_ id: String, progress: (String) -> Void) -> String? {
        let tries = keyedTries(id)
        setKeyedTries(id, tries + 1) // first: a failure isn't retried forever
        // The key was a MASQUE one, so MASQUE is what to go back to if the setting can't be read.
        let before = protocolName ?? "MASQUE"
        if let _ = ensureWireGuardKey(progress: progress) {
            restoreProtocol(before)
            Log.write("WARP keeps its MASQUE key for now (protocol back to \(before))")
            return nil
        }
        // Re-keyed, or nothing to do / WireGuard refused (managed): settled either way.
        setKeyedTries(id, settled)
        return keyKind() == .masque ? nil : before
    }

    /// Back to the protocol WARP had before `setupRekey`: Cloudflare's default (`reset`, so it
    /// isn't then taken for a choice the user made), or WireGuard as it was.
    private static func restoreProtocol(_ before: String) {
        if before.caseInsensitiveCompare("WireGuard") != .orderedSame { cmd(["tunnel", "protocol", "reset"]) }
    }

    /// WireGuard didn't connect after `setupRekey` where MASQUE had: back to the protocol it had
    /// (`before`), with a key for it (Cloudflare was reachable a moment ago). Nothing to undo if
    /// it was on WireGuard already. Leaves WARP disconnected.
    static func undoSetupRekey(_ before: String) {
        guard before.caseInsensitiveCompare("WireGuard") != .orderedSame else { return }
        Log.write("WARP: WireGuard doesn't get through here; back to Cloudflare's default protocol")
        cmd(["disconnect"])
        restoreProtocol(before)
        // A fixed endpoint only answers WireGuard: on MASQUE it would never connect anywhere.
        cmd(["tunnel", "endpoint", "reset"])
        cmd(["tunnel", "rotate-keys"])
        Log.write("WARP's key after going back: \(keyKind().map { "\($0)" } ?? "unknown")")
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
        // One last look: a connection that came up while the last status was being read counts
        // (else the caller tears down a tunnel that just worked).
        return status() == "Connected"
    }

    /// Tries each candidate endpoint over WireGuard until WARP connects. Leaves WARP connected
    /// on the winner. If none works, disconnects and puts back the override it started with (an
    /// endpoint that worked before), or removes the override if there was none.
    /// `progress` is called (on the calling thread) before each attempt. Runs for minutes at worst.
    static func findEndpoint(maxTries: Int = 16, progress: (Int, String) -> Void) -> Result<String, Failure> {
        // Put back afterwards if nothing better is found: an endpoint that worked before may just
        // have been slow this time, and without it the next connect starts on WARP's own
        // addresses, which a network like this blocks.
        let prior = endpointOverride()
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
            let started = Date()
            if waitConnected(14) {
                Log.write("WARP connected via \(ep) after \(String(format: "%.1f", Date().timeIntervalSince(started))) s")
                return .success(ep)
            }
            Log.write("WARP endpoint \(ep) did not connect")
        }
        cmd(["disconnect"])
        if let prior, !prior.isEmpty {
            Log.write("WARP endpoint search found nothing new; keeping \(prior)")
            cmd(["tunnel", "endpoint", "set", prior])
        } else {
            cmd(["tunnel", "endpoint", "reset"])
        }
        return outcome
    }
}
