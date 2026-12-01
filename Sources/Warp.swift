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

    /// Cloudflare's WARP app, for "Open WARP".
    static let appPath = "/Applications/Cloudflare WARP.app"
    static let appBundleID = "com.cloudflare.1dot1dot1dot1.macos"

    /// Seconds each try waits for "Connected" (the first try and each address in the search).
    /// 18: on a blocking campus network a round trip takes about 1.3 s, and a working address
    /// can need most of that wait before WARP says "Connected".
    static let tryTimeout = 18
    /// Seconds each try takes on top of `tryTimeout` (disconnect, endpoint set, connect and the
    /// status reads), for the time estimates. Tune it from the "try took" lines in the log.
    static let tryOverhead = 4
    /// Most addresses one search tries.
    static let maxTries = 16
    /// Addresses one search tries: `maxTries`, or fewer if there aren't that many.
    static var searchTries: Int { min(maxTries, candidates.count) }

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
    static func status() -> String? { statusAndReason()?.status }

    /// The status and its "reason" ("Manual", ...). nil if warp-cli is missing or not answering.
    static func statusAndReason() -> (status: String, reason: String?)? {
        let r = cmd(["-j", "status"])
        return parseStatus(exit: r.status, out: r.out)
    }

    /// `warp-cli -j status` output to (status, reason). A WARP whose setup isn't done may not
    /// print JSON at all; when its words mention the registration, that is kept as the reason so
    /// the panel can say "Finish WARP's setup first" (not "WARP isn't responding").
    static func parseStatus(exit: Int32, out: String) -> (status: String, reason: String?)? {
        if exit == 0, let start = out.firstIndex(of: "{"), let end = out.lastIndex(of: "}"), start < end,
           let obj = try? JSONSerialization.jsonObject(with: Data(out[start...end].utf8)) as? [String: Any],
           let st = obj["status"] as? String {
            let reason: String?
            switch obj["reason"] {
            case let r as String: reason = r
            case let r?: reason = "\(r)"
            case nil: reason = nil
            }
            return (st, reason)
        }
        let words = out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if words.range(of: "registration", options: .caseInsensitive) != nil {
            return ("Unregistered", String(words.prefix(160)))
        }
        return nil
    }

    /// WARP's first-time setup (its terms) isn't done: the status isn't one of the usual three
    /// and mentions the registration. Unverified on a fresh install; a miss only means the
    /// refusal after a click says it instead.
    static func needsSetup(status: String?, reason: String?) -> Bool {
        guard let status, !["Connected", "Connecting", "Disconnected"].contains(status) else { return false }
        return "\(status) \(reason ?? "")".range(of: "registration", options: .caseInsensitive) != nil
    }

    static func endpointOverride() -> String? { endpointOverride(in: cmd(["settings"]).out) }

    /// The "Override WARP endpoint:" of `warp-cli settings`.
    static func endpointOverride(in settings: String) -> String? {
        for line in settings.split(separator: "\n") where line.contains("Override WARP endpoint:") {
            let v = line.components(separatedBy: "Override WARP endpoint:").last?.trimmingCharacters(in: .whitespaces) ?? ""
            return v.isEmpty ? nil : v
        }
        return nil
    }

    /// The "Mode:" of `warp-cli settings`: "Warp", "WarpWithDnsOverHttps", "DnsOverHttps",
    /// "WarpProxy on port 40000", "TunnelOnly"... (not the "Exclude mode" list header).
    static func mode(in settings: String) -> String? {
        guard let line = settings.components(separatedBy: .newlines).first(where: { $0.contains("Mode:") && !$0.contains("mode:") }),
              let value = line.components(separatedBy: "Mode:").dropFirst().first?.trimmingCharacters(in: .whitespaces),
              !value.isEmpty else { return nil }
        return value
    }

    /// Whether the mode carries all traffic through WARP: not the DNS-only modes or the local
    /// proxy mode. nil when the mode is unknown.
    static func fullTunnel(_ mode: String?) -> Bool? {
        guard let m = mode else { return nil }
        return (m.hasPrefix("Warp") && !m.hasPrefix("WarpProxy")) || m.hasPrefix("TunnelOnly")
    }

    /// The endpoint override and the mode, from one `warp-cli settings`.
    static func settingsInfo() -> (endpoint: String?, mode: String?) {
        let out = cmd(["settings"]).out
        return (endpointOverride(in: out), mode(in: out))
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

    /// What `ensureWireGuardKey` did.
    enum KeyStep: Equatable {
        /// No MASQUE key, the key can't be read, or WARP refused WireGuard (a managed profile).
        case notNeeded
        /// WARP has a WireGuard key now.
        case rekeyed
        /// WARP kept its MASQUE key: Cloudflare's API can't be reached here. Why, for the log
        /// and "Technical details".
        case failed(detail: String)
    }

    /// Makes sure WARP has a WireGuard key, re-keying (protocol set to WireGuard first) if it has
    /// a MASQUE one. Leaves WARP disconnected when it re-keys. Only ever called when WARP is
    /// (about to be) set to WireGuard, where a MASQUE key is the broken state.
    static func ensureWireGuardKey(progress: (WarpActivity) -> Void) -> KeyStep {
        guard keyKind() == .masque else { return .notNeeded }
        Log.write("WARP's key is for MASQUE; getting a WireGuard key")
        progress(.finishingSetup)
        cmd(["disconnect"])
        let set = cmd(["tunnel", "protocol", "set", "WireGuard"])
        if set.status != 0 { Log.write("warp-cli tunnel protocol set WireGuard failed: \(set.out.trimmingCharacters(in: .whitespacesAndNewlines))") }
        guard protocolIsWireGuard else {
            Log.write("WARP did not switch to WireGuard; not re-keying")
            return .notNeeded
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
            return .rekeyed
        }
        var why = r.out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if why.hasPrefix("Error:") { why = String(why.dropFirst(6)) }
        why = why.trimmingCharacters(in: .whitespaces)
        while why.hasSuffix(".") { why.removeLast() }
        if r.status == 0 || why.isEmpty { why = r.status == 0 ? "WARP kept its MASQUE key" : "warp-cli exit status \(r.status)" }
        if why.count > 120 { why = why.prefix(117) + "…" }
        Log.write("WARP could not get a WireGuard key: \(r.out.trimmingCharacters(in: .whitespacesAndNewlines)) (exit \(r.status))")
        return .failed(detail: "WARP's key only works with MASQUE; warp-cli tunnel rotate-keys: \(why)")
    }

    /// Why the hotspot card (`needsHotspot`) no longer applies, or nil to keep it: the key now
    /// reads as WireGuard, the protocol isn't WireGuard any more (the user reset it), or WARP has
    /// a new registration. A key that can't be read keeps it.
    static func hotspotSettled(key: KeyKind?, protocolName: String?, deviceID: String?, savedDeviceID: String?) -> String? {
        if key == .wireGuard { return "its key is a WireGuard key now" }
        if let p = protocolName, p.caseInsensitiveCompare("WireGuard") != .orderedSame { return "its protocol is \(p) now" }
        if let id = deviceID, let saved = savedDeviceID, id != saved { return "it has a new registration" }
        return nil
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
    static func setupRekey(_ id: String, progress: (WarpActivity) -> Void) -> String? {
        let tries = keyedTries(id)
        setKeyedTries(id, tries + 1) // first: a failure isn't retried forever
        // The key was a MASQUE one, so MASQUE is what to go back to if the setting can't be read.
        let before = protocolName ?? "MASQUE"
        if case .failed = ensureWireGuardKey(progress: progress) {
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

    /// How a WARP job ended, when it didn't end connected.
    enum Failure: Error, Equatable {
        /// The search tried `tried` addresses and none connected.
        case noEndpoint(tried: Int)
        /// warp-cli refused to connect; its own words (empty if it said nothing).
        case refused(String)
        /// WARP has a MASQUE key and couldn't get another here: the hotspot card.
        case noKey(String)
        /// WARP didn't come back on after the setup step.
        case reconnectFailed

        /// What the card shows; nil for `noKey`, which is the hotspot card (`needsHotspot`).
        var problem: WarpProblem? {
            switch self {
            case .noEndpoint(let n): return .noAddress(tried: n)
            case .refused(let out): return Warp.classifyRefusal(out)
            case .noKey: return nil
            case .reconnectFailed: return .reconnectFailed
            }
        }
    }

    /// A refusal that mentions WARP's registration or terms means its setup isn't done;
    /// anything else is a plain refusal. Either way its words only go under "Technical details".
    static func classifyRefusal(_ out: String) -> WarpProblem {
        let why = out.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        if why.isEmpty { return .refused(detail: nil) }
        if why.range(of: "registration", options: .caseInsensitive) != nil
            || why.range(of: "terms", options: .caseInsensitive) != nil {
            return .notSetUp(detail: why)
        }
        return .refused(detail: why)
    }

    /// Asks WARP to connect. nil if it accepted.
    static func connect() -> Failure? {
        let r = cmd(["connect"])
        guard r.status != 0 else { return nil }
        return refused(r.out)
    }

    private static func refused(_ out: String) -> Failure {
        let why = out.trimmingCharacters(in: .whitespacesAndNewlines)
        Log.write("warp-cli connect failed: \(why.isEmpty ? "(no output)" : why)")
        return .refused(why)
    }
    static func disconnect() { cmd(["disconnect"]) }

    /// Whether this Mac has an IPv4 route to WARP's addresses (a hotspot on an IPv6-only mobile
    /// network has none). Connects a UDP socket, which sends nothing. Only "network unreachable"
    /// (or "no route to host") counts as no route; anything inconclusive counts as a route.
    static func hasIPv4Route(to ip: String = "188.114.97.1", port: UInt16 = 854) -> Bool {
        let fd = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP)
        guard fd >= 0 else { return true }
        defer { close(fd) }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = port.bigEndian
        guard inet_pton(AF_INET, ip, &addr.sin_addr) == 1 else { return true }
        let r = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        if r == 0 { return true }
        let e = errno
        return e != ENETUNREACH && e != EHOSTUNREACH
    }

    /// Waits up to `seconds` for "Connected". Bound by the clock, not a count of reads: each
    /// status read itself takes time.
    static func waitConnected(_ seconds: Int) -> Bool {
        let deadline = Date().addingTimeInterval(TimeInterval(seconds))
        while Date() < deadline {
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
    /// `progress(i, n)` is called (on the calling thread) before each attempt. Runs for minutes at worst.
    static func findEndpoint(maxTries: Int = Warp.maxTries, progress: (Int, Int) -> Void) -> Result<String, Failure> {
        // Put back afterwards if nothing better is found: an endpoint that worked before may just
        // have been slow this time, and without it the next connect starts on WARP's own
        // addresses, which a network like this blocks.
        let prior = endpointOverride()
        cmd(["tunnel", "protocol", "set", "WireGuard"])
        let list = Array(candidates.prefix(maxTries))
        var tried = 0
        var refusal: Failure?
        for (i, ep) in list.enumerated() {
            progress(i + 1, list.count)
            tried = i + 1
            let tryStarted = Date()
            Log.write("WARP: trying \(ep) (\(i + 1) of \(list.count))")
            cmd(["disconnect"])
            cmd(["tunnel", "endpoint", "set", ep])
            let r = cmd(["connect"])
            if r.status != 0 {
                // WARP itself refused (not set up, or another problem): no endpoint will help.
                refusal = refused(r.out)
                break
            }
            let started = Date()
            if waitConnected(tryTimeout) {
                Log.write("WARP connected via \(ep) after \(String(format: "%.1f", Date().timeIntervalSince(started))) s (try took \(String(format: "%.1f", Date().timeIntervalSince(tryStarted))) s)")
                return .success(ep)
            }
            Log.write("WARP endpoint \(ep) did not connect (try took \(String(format: "%.1f", Date().timeIntervalSince(tryStarted))) s)")
        }
        cmd(["disconnect"])
        if let prior, !prior.isEmpty {
            Log.write("WARP endpoint search found nothing new; keeping \(prior)")
            cmd(["tunnel", "endpoint", "set", prior])
        } else {
            cmd(["tunnel", "endpoint", "reset"])
        }
        return .failure(refusal ?? .noEndpoint(tried: tried))
    }
}
