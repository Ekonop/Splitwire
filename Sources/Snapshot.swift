import AppKit
import SwiftUI

/// `Splitwire --snapshot <dir>` renders the popover and Settings window in sample states,
/// light and dark, to PNGs, then exits. For checking the UI without touching the proxy
/// settings or the running copy. Not used in normal runs.
enum Snapshot {
    static func run(to dir: String) {
        NSApplication.shared.setActivationPolicy(.prohibited)
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)

        func r(_ h: String, _ v: Verdict, _ d: String) -> SiteResult { SiteResult(host: h, verdict: v, detail: d) }
        let mixed = [r("store.steampowered.com", .pass, "HTTP 200"), r("steamcommunity.com", .blocked, "connection reset after the TLS hello"),
                     r("epicgames.com", .pass, "HTTP 403"), r("gog.com", .pass, "HTTP 200"),
                     r("discord.com", .blocked, "no answer (timed out)"), r("www.reddit.com", .unreachable, "proxy could not connect (IP block or no network)")]
        let states: [(String, (AppModel) -> Void)] = [
            ("warp-only", { m in m.phase = .off; m.warpLoaded = true; m.warpStatus = "Connected"; m.warpEndpoint = "188.114.97.1:854"
                m.results = mixed.map { r($0.host, .pass, "HTTP 200") }; m.lastCheck = Date() }),
            ("warp-connecting", { m in m.phase = .off; m.warpLoaded = true; m.warpStatus = "Disconnected"; m.warpBusy = "Trying 188.114.98.1:500 (2 of 16)…" }),
            ("no-warp", { m in m.phase = .on; m.activePort = 1080; m.results = mixed; m.lastCheck = Date(); m.warpInstalled = false }),
            ("get-warp-downloading", { m in m.phase = .off; m.warpInstalled = false; m.warpGet = .downloading(42) }),
            ("get-warp-opened", { m in m.phase = .off; m.warpInstalled = false; m.warpGet = .opened }),
            ("get-warp-failed", { m in m.phase = .off; m.warpInstalled = false
                m.warpMessage = "Couldn't download WARP (the request timed out). Its page is open in your browser instead. If that doesn't load either, this network blocks Cloudflare: download WARP once on your phone's hotspot." }),
            ("off", { m in m.phase = .off; m.warpLoaded = true; m.warpStatus = "Disconnected"; m.warpEndpoint = "188.114.97.1:854" }),
            ("starting", { m in m.phase = .starting; m.wantOn = true; m.pending = 1; m.warpLoaded = true; m.warpStatus = "Disconnected" }),
            ("on-mixed", { m in m.phase = .on; m.activePort = 1080; m.results = mixed; m.lastCheck = Date().addingTimeInterval(-40)
                m.checking = true
                m.warpLoaded = true; m.warpStatus = "Disconnected"; m.warpEndpoint = "188.114.97.1:854" }),
            ("on-warp", { m in m.phase = .on; m.activePort = 1080; m.results = mixed.map { r($0.host, .pass, "HTTP 200") }
                m.lastCheck = Date(); m.warpLoaded = true; m.warpStatus = "Connected"; m.warpEndpoint = "188.114.97.1:854" }),
            ("failed", { m in m.phase = .failed("ciadpi exited (status 9): listen: Address already in use")
                m.warpLoaded = true; m.warpBusy = "Trying 188.114.98.1:500 (2 of 16)…" }),
            ("many-sites", { m in m.phase = .on; m.activePort = 1080; m.lastCheck = Date()
                m.results = (mixed + mixed.map { r("x." + $0.host, .pass, "HTTP 200") } + mixed.prefix(3).map { r("y." + $0.host, .pass, "HTTP 200") })
                m.warpInstalled = false }),
            ("vpn-warpfail", { m in m.phase = .on; m.activePort = 1080; m.note = "A VPN carries all traffic (utun4), so the bypass may not apply."
                m.warpLoaded = true; m.warpStatus = "Disconnected"
                m.warpMessage = "No endpoint got through. The network seems to block WARP by address; Show Log lists the ones tried." }),
        ]
        for (look, name) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            for (state, setup) in states {
                let m = AppModel()
                m.warpInstalled = true
                setup(m)
                render(PopoverView(sitesOpenOverride: state != "off").environmentObject(m), size: nil, appearance: name, to: "\(dir)/popover-\(state)-\(look).png")
            }
            for pane in SettingsPane.allCases {
                let m = AppModel()
                m.loginEnabled = true
                if pane == .general { m.flagsError = "ciadpi refused to start: invalid value: --tlsrec 1+x" }
                render(pane.view(m), size: pane.size, appearance: name, to: "\(dir)/settings-\(pane.title)-\(look).png")
            }
        }
    }

    static func render<V: View>(_ view: V, size: NSSize?, appearance: NSAppearance.Name, to path: String) {
        let host = NSHostingView(rootView: view.background(Color(nsColor: .windowBackgroundColor)))
        host.appearance = NSAppearance(named: appearance)
        let s = size ?? host.fittingSize
        let w = NSWindow(contentRect: NSRect(origin: NSPoint(x: -10_000, y: -10_000), size: s),
                         styleMask: [.borderless], backing: .buffered, defer: false)
        w.appearance = NSAppearance(named: appearance)
        w.contentView = host
        host.frame = NSRect(origin: .zero, size: s)
        w.orderFrontRegardless()
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date().addingTimeInterval(0.4))
        guard let rep = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return }
        host.cacheDisplay(in: host.bounds, to: rep)
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: path))
        w.orderOut(nil)
    }
}
