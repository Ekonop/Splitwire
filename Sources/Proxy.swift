import Foundation
import Network

// MARK: - PAC server

/// Serves the proxy auto-config file on http://127.0.0.1:<port>/splitwire.pac.
///
/// Why PAC rather than a plain SOCKS setting: it fails open. Checked on this Mac with
/// URLSession: while ciadpi runs, traffic goes through it; if ciadpi dies, the PAC's
/// "; DIRECT" fallback applies; if this app dies, the PAC URL stops answering and macOS
/// goes direct. So a crash can never leave the Mac without internet. (A file:// PAC URL
/// is ignored by macOS, hence the tiny HTTP server.)
final class PACServer {
    private var listener: NWListener?
    private let queue = DispatchQueue(label: "pac")
    private let lock = NSLock()
    private var body = "function FindProxyForURL(url, host) { return \"DIRECT\"; }\n"
    private(set) var port: Int = 0
    /// Bumped whenever the script changes, so the URL changes too and nothing keeps a stale copy.
    private(set) var version = 0
    private var _failure: String?
    /// Set if the listener fails; macOS then goes direct. Readable from any thread.
    var failure: String? { lock.lock(); defer { lock.unlock() }; return _failure }
    func recordFailure(_ msg: String) { lock.lock(); _failure = msg; lock.unlock() }
    /// Called on the main queue when the listener fails.
    var onFailure: ((String) -> Void)?

    var url: String {
        lock.lock(); defer { lock.unlock() }
        return "http://127.0.0.1:\(port)/splitwire.pac?v=\(version)"
    }

    /// True for any URL this app ever set, whatever the version or port. The path is
    /// distinctive so another local tool's proxy.pac is never mistaken for ours.
    static func isOurs(_ url: String?) -> Bool {
        guard let u = url, u.hasPrefix("http://127.0.0.1:") else { return false }
        return u.contains("/splitwire.pac")
            || u.contains("/byedpibar.pac")                       // earlier name of this app
            || u.hasPrefix("http://127.0.0.1:19580/proxy.pac")   // its first builds
    }

    func start(preferredPort: Int) throws {
        port = freePort(from: preferredPort)
        let params = NWParameters.tcp
        params.allowLocalEndpointReuse = true
        params.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: UInt16(port))!)
        let l = try NWListener(using: params)
        l.newConnectionHandler = { [weak self] conn in self?.serve(conn) }
        l.stateUpdateHandler = { [weak self] state in
            var msg: String?
            switch state {
            case .failed(let e): msg = "PAC server failed: \(e)"
            case .cancelled: msg = "PAC server stopped"
            default: break
            }
            if let msg {
                guard let self else { return }
                self.lock.lock(); self._failure = msg; self.lock.unlock()
                DispatchQueue.main.async { self.onFailure?(msg) }
            }
        }
        l.start(queue: queue)
        listener = l
    }

    /// socksPort nil => everything DIRECT. domains empty => route every non-local host.
    /// Returns true if the script changed (and so did `url`).
    @discardableResult
    func update(socksPort: Int?, domains: [String]) -> Bool {
        let text = PACServer.script(socksPort: socksPort, domains: domains)
        lock.lock(); defer { lock.unlock() }
        guard text != body else { return false }
        body = text
        version += 1
        return true
    }

    func currentScript() -> String {
        lock.lock(); defer { lock.unlock() }; return body
    }

    static func script(socksPort: Int?, domains: [String]) -> String {
        guard let p = socksPort else {
            return "function FindProxyForURL(url, host) { return \"DIRECT\"; }\n"
        }
        // Only plain host names reach here (normalizeHost), but never let a quote break the script.
        let list = domains.compactMap(normalizeHost).map { "\"\($0)\"" }.joined(separator: ", ")
        return """
        var PROXY = "SOCKS5 127.0.0.1:\(p); SOCKS 127.0.0.1:\(p); DIRECT";
        var ONLY = [\(list)];
        function FindProxyForURL(url, host) {
          host = host.toLowerCase();
          if (isPlainHostName(host) || host == "localhost" || shExpMatch(host, "*.local")) return "DIRECT";
          if (/^[0-9.]+$/.test(host)) {
            if (isInNet(host, "127.0.0.0", "255.0.0.0") || isInNet(host, "10.0.0.0", "255.0.0.0") ||
                isInNet(host, "172.16.0.0", "255.240.0.0") || isInNet(host, "192.168.0.0", "255.255.0.0") ||
                isInNet(host, "169.254.0.0", "255.255.0.0") || isInNet(host, "100.64.0.0", "255.192.0.0")) return "DIRECT";
          }
          if (host.indexOf(":") >= 0) return "DIRECT";
          if (ONLY.length == 0) return PROXY;
          for (var i = 0; i < ONLY.length; i++) {
            var d = ONLY[i];
            if (host == d || dnsDomainIs(host, "." + d)) return PROXY;
          }
          return "DIRECT";
        }

        """
    }

    private func serve(_ conn: NWConnection) {
        conn.start(queue: queue)
        conn.receive(minimumIncompleteLength: 1, maximumLength: 16384) { [weak self] _, _, _, _ in
            guard let self else { conn.cancel(); return }
            self.lock.lock(); let b = self.body; self.lock.unlock()
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\n" +
                "Content-Length: \(b.utf8.count)\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
            conn.send(content: Data((head + b).utf8), completion: .contentProcessed { _ in conn.cancel() })
        }
    }
}

// MARK: - System proxy settings (networksetup)

struct AutoProxyState: Codable {
    var url: String?
    var enabled: Bool
}

enum SystemProxy {
    static let tool = "/usr/sbin/networksetup"

    /// Enabled network services that have a hardware device (Wi-Fi, Ethernet, ...).
    /// VPN services (Tailscale, Turbo VPN) have no device and are skipped.
    static func hardwareServices() -> [String] {
        let out = run(tool, ["-listnetworkserviceorder"]).out
        var result: [String] = []
        var pending: String?
        for line in out.split(separator: "\n").map(String.init) {
            if line.hasPrefix("("), let close = line.firstIndex(of: ")"), !line.hasPrefix("(Hardware") {
                let name = line[line.index(after: close)...].trimmingCharacters(in: .whitespaces)
                pending = line.hasPrefix("(*)") ? nil : name   // "(*) Name" = disabled service
            } else if line.hasPrefix("(Hardware Port:"), let name = pending {
                if let r = line.range(of: "Device: "), !line[r.upperBound...].hasPrefix(")") {
                    result.append(name)
                }
                pending = nil
            }
        }
        return result
    }

    static func get(_ service: String) -> AutoProxyState {
        let out = run(tool, ["-getautoproxyurl", service]).out
        var url: String?
        var enabled = false
        for line in out.split(separator: "\n") {
            if line.hasPrefix("URL: ") {
                let v = String(line.dropFirst(5)).trimmingCharacters(in: .whitespaces)
                url = (v == "(null)" || v.isEmpty) ? nil : v
            } else if line.hasPrefix("Enabled: ") {
                enabled = line.hasSuffix("Yes")
            }
        }
        return AutoProxyState(url: url, enabled: enabled)
    }

    /// Sets (and enables) the auto-config URL.
    @discardableResult
    static func set(_ service: String, url: String) -> Bool {
        run(tool, ["-setautoproxyurl", service, url]).status == 0
    }

    /// Puts a service back the way it was. Setting a URL re-enables auto-config as a side
    /// effect, so the state is switched off last when it was off before.
    @discardableResult
    static func restore(_ service: String, to prev: AutoProxyState) -> Bool {
        // A previous URL that is our own (left by a crash) counts as "no auto-config".
        let url = PACServer.isOurs(prev.url) ? nil : prev.url
        var ok = true
        if let u = url { ok = run(tool, ["-setautoproxyurl", service, u]).status == 0 && ok }
        let on = prev.enabled && url != nil
        ok = run(tool, ["-setautoproxystate", service, on ? "on" : "off"]).status == 0 && ok
        return ok
    }

    /// Interface of the default route (e.g. "en0", or "utun4" when a VPN carries all traffic).
    static func defaultInterface() -> String? {
        let out = run("/sbin/route", ["-n", "get", "default"]).out
        for line in out.split(separator: "\n") where line.contains("interface:") {
            return line.split(separator: ":").last?.trimmingCharacters(in: .whitespaces)
        }
        return nil
    }
}
