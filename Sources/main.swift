import AppKit
import ServiceManagement

// MARK: - Settings

enum Defaults {
    /// Record splitting first; on a reset or bad TLS reply ciadpi retries the connection
    /// with the next group and remembers per IP which one worked. (macOS builds of ciadpi
    /// have no decoy/-f support, so splitting is all there is.)
    static let flags = "--tlsrec 1+s -A torst,ssl_err --tlsrec 1:30:1+s -A torst,ssl_err --tlsrec 1+s -d 1+s"
    /// Checked through the bypass every 90 s. Keep it short: each is one HTTPS request.
    static let sites = ["store.steampowered.com", "steamcommunity.com", "epicgames.com", "gog.com",
                        "discord.com", "www.reddit.com"]
    /// Used only with "Route Only Listed Domains". Subdomains are included.
    static let routed = [
        // Steam
        "steampowered.com", "steamcommunity.com", "steamstatic.com", "steamserver.net",
        "steamcontent.com", "steamusercontent.com", "valvesoftware.com", "steam-chat.com",
        // Epic
        "epicgames.com", "epicgames.dev", "epicgamescdn.com", "unrealengine.com", "fortnite.com",
        // GOG
        "gog.com", "gogalaxy.com", "gog-statics.com",
        // Other stores and launchers
        "ea.com", "origin.com", "ubisoft.com", "ubi.com", "battle.net", "blizzard.com",
        "riotgames.com", "leagueoflegends.com", "rockstargames.com", "itch.io", "itch.zone",
        "humblebundle.com", "xbox.com", "playstation.com",
        // Mods
        "nexusmods.com", "moddb.com",
        // Chat and communities
        "discord.com", "discord.gg", "discordapp.com", "discordapp.net", "discord.media",
        "reddit.com", "redd.it", "redditmedia.com", "redditstatic.com",
        "telegram.org", "t.me", "twitch.tv", "ttvnw.net",
    ]
    static let socksPort = 1080
    /// Not 19580, which the app used under its earlier name, so both can't fight over it.
    static let pacPort = 19590
}

final class Settings {
    private let d = UserDefaults.standard
    var flags: String {
        get { d.string(forKey: "flags") ?? Defaults.flags }
        set { d.set(newValue, forKey: "flags") }
    }
    var sites: [String] {
        get { d.stringArray(forKey: "sites") ?? Defaults.sites }
        set { d.set(newValue, forKey: "sites") }
    }
    var routed: [String] {
        get { d.stringArray(forKey: "routed") ?? Defaults.routed }
        set { d.set(newValue, forKey: "routed") }
    }
    var onlyRouted: Bool {
        get { d.bool(forKey: "onlyRouted") }
        set { d.set(newValue, forKey: "onlyRouted") }
    }
    /// Whether the bypass should be on (restored at next launch).
    var wantOn: Bool {
        get { d.bool(forKey: "wantOn") }
        set { d.set(newValue, forKey: "wantOn") }
    }
    /// Services whose auto-proxy setting we changed, with what they were before.
    /// Written *before* touching any setting so a crash can always be undone.
    var owned: [String: AutoProxyState] {
        get {
            guard let data = d.data(forKey: "owned") else { return [:] }
            return (try? JSONDecoder().decode([String: AutoProxyState].self, from: data)) ?? [:]
        }
        set {
            if newValue.isEmpty { d.removeObject(forKey: "owned") }
            else { d.set(try? JSONEncoder().encode(newValue), forKey: "owned") }
            d.synchronize()
        }
    }
}

// MARK: - App

enum Phase: Equatable {
    case off, starting, on, failed(String)
}

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    let settings = Settings()
    let pac = PACServer()
    var engine: Engine!
    var statusItem: NSStatusItem!
    var phase: Phase = .off
    var results: [SiteResult] = []
    var directResults: [SiteResult] = []
    var lastCheck: Date?
    var checking = false
    var note: String?
    var timer: Timer?
    var signalSources: [DispatchSourceSignal] = []
    /// Progress text while a WARP connect / endpoint search runs in the background.
    var warpBusy: String?
    var ciadpiPath: String { Bundle.main.resourceURL!.appendingPathComponent("ciadpi").path }

    // MARK: Launch / quit

    func applicationDidFinishLaunching(_ n: Notification) {
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: Bundle.main.bundleIdentifier ?? "")
            .filter { $0 != NSRunningApplication.current }
        if !others.isEmpty { NSApp.terminate(nil); return }

        Log.open()
        Log.write("---- Splitwire started")
        engine = Engine(binary: ciadpiPath)
        engine.onUnexpectedExit = { [weak self] msg in self?.engineDied(msg) }

        recoverFromCrash()

        pac.onFailure = { [weak self] msg in
            guard let self, self.phase == .on || self.phase == .starting else { Log.write(msg); return }
            self.fail(msg)
        }
        do { try pac.start(preferredPort: Defaults.pacPort) }
        catch { Log.write("PAC server failed: \(error)") }
        pac.update(socksPort: nil, domains: [])

        for sig in [SIGTERM, SIGHUP, SIGINT] {
            signal(sig, SIG_IGN)
            let src = DispatchSource.makeSignalSource(signal: sig, queue: .main)
            src.setEventHandler { NSApp.terminate(nil) }
            src.resume()
            signalSources.append(src)
        }

        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let menu = NSMenu()
        menu.delegate = self
        menu.autoenablesItems = false
        statusItem.menu = menu
        refreshIcon()

        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + 8) { if self?.phase == .on { self?.check(direct: false) } }
        }
        timer = Timer.scheduledTimer(withTimeInterval: 90, repeats: true) { [weak self] _ in
            if self?.phase == .on { self?.check(direct: false) }
        }

        if settings.wantOn { turnOn() }
    }

    func applicationWillTerminate(_ n: Notification) {
        guard engine != nil else { return }
        shutdownBypass()
        Log.write("---- Splitwire quit")
    }

    /// Undo whatever an earlier run left behind if it was killed or crashed.
    func recoverFromCrash() {
        Engine.killOrphans(binary: ciadpiPath)
        guard !settings.owned.isEmpty else { return }
        Log.write("restoring proxy settings left by an earlier run")
        restoreOwned()
    }

    /// Puts every service we changed back; keeps the ones that failed for next time.
    func restoreOwned() {
        var owned = settings.owned
        guard !owned.isEmpty else { return }
        for (service, prev) in owned {
            if SystemProxy.restore(service, to: prev) {
                owned[service] = nil
                Log.write("proxy settings restored on \(service)")
            } else {
                Log.write("could not restore proxy settings on \(service); will retry")
            }
        }
        settings.owned = owned
    }

    /// Updates the PAC script; when it changed and the bypass is on, points the services at
    /// the new versioned URL so nothing keeps using a cached copy.
    func applyPAC(socksPort: Int?) {
        let domains = settings.onlyRouted ? settings.routed : []
        guard pac.update(socksPort: socksPort, domains: domains), socksPort != nil else { return }
        for s in settings.owned.keys where !SystemProxy.set(s, url: pac.url) {
            Log.write("could not update proxy auto-config on \(s)")
        }
    }

    // MARK: On / off

    func turnOn() {
        guard phase != .starting else { return }
        settings.wantOn = true
        phase = .starting
        note = nil
        results = []
        refreshIcon()

        let port = freePort(from: Defaults.socksPort, excluding: [pac.port])
        do {
            try engine.start(flags: settings.flags, port: port)
        } catch {
            fail(error.localizedDescription)
            return
        }
        Log.write("ciadpi started on 127.0.0.1:\(port) with: \(settings.flags)")
        if let f = pac.failure { fail(f); return }
        applyPAC(socksPort: port)

        // Point every hardware network service at our PAC URL; remember what was there
        // (never our own URL: that would make "restore" re-enable us).
        var owned = settings.owned
        let services = SystemProxy.hardwareServices()
        for s in services where owned[s] == nil {
            var prev = SystemProxy.get(s)
            if PACServer.isOurs(prev.url) { prev = AutoProxyState(url: nil, enabled: false) }
            owned[s] = prev
        }
        settings.owned = owned
        var failedServices: [String] = []
        for s in services where !SystemProxy.set(s, url: pac.url) { failedServices.append(s) }
        if !failedServices.isEmpty { Log.write("could not set proxy on: \(failedServices.joined(separator: ", "))") }
        Log.write("proxy auto-config set on: \(services.joined(separator: ", "))")

        if let iface = SystemProxy.defaultInterface(), iface.hasPrefix("utun") {
            note = "A VPN carries all traffic (\(iface)); the bypass may not apply."
        }
        // ciadpi may have died while the settings were being changed.
        guard engine.isRunning, phase == .starting else {
            if phase == .starting { fail("ciadpi stopped while starting") }
            return
        }
        phase = .on
        refreshIcon()
        check(direct: false)
    }

    func turnOff() {
        settings.wantOn = false
        shutdownBypass()
        phase = .off
        results = []
        note = nil
        refreshIcon()
    }

    /// PAC to DIRECT first, then settings back, then the engine: never a moment where
    /// macOS is pointed at a dead proxy.
    func shutdownBypass() {
        pac.update(socksPort: nil, domains: [])
        restoreOwned()
        if engine.isRunning { engine.stop(); Log.write("ciadpi stopped") }
    }

    func engineDied(_ msg: String) {
        Log.write(msg)
        shutdownBypass()
        fail(msg)
    }

    func fail(_ msg: String) {
        Log.write("error: \(msg)")
        shutdownBypass()
        phase = .failed(msg)
        refreshIcon()
    }

    /// Restart ciadpi with new flags / PAC with new scope, keeping the proxy settings.
    func applyChanges() {
        guard phase == .on || phase.isFailed else { return }
        if phase.isFailed { turnOn(); return }
        let port = engine.port
        do {
            try engine.start(flags: settings.flags, port: port)
            Log.write("ciadpi restarted with: \(settings.flags)")
            applyPAC(socksPort: port)
            check(direct: false)
        } catch { fail(error.localizedDescription) }
    }

    // MARK: Health check

    func check(direct: Bool) {
        guard phase == .on, !checking else { return }
        checking = true
        refreshIcon()
        let sites = settings.sites
        let port = engine.port
        let pacURL = pac.url
        DispatchQueue.global().async {
            // Is macOS actually being told to use the proxy? (Fetch the PAC as macOS would.)
            let served = run("/usr/bin/curl", ["-s", "--max-time", "3", pacURL]).out
            let pacOK = served.contains("127.0.0.1:\(port)")
            let via = probeAll(sites, socksPort: port)
            let dir = direct ? probeAll(sites, socksPort: nil) : nil
            DispatchQueue.main.async {
                self.checking = false
                guard self.phase == .on else { return }
                if !pacOK {
                    self.fail("the proxy auto-config file is not being served")
                    return
                }
                self.results = via
                if let dir { self.directResults = dir }
                self.lastCheck = Date()
                let summary = via.map { "\($0.host)=\($0.verdict)" }.joined(separator: " ")
                Log.write("check: \(summary)")
                self.refreshIcon()
            }
        }
    }

    var passCount: Int { results.filter { $0.verdict == .pass }.count }

    // MARK: UI

    func refreshIcon() {
        guard let button = statusItem?.button else { return }
        let symbol: String
        var tip = "Splitwire"
        switch phase {
        case .off: symbol = "shield.slash"; tip += ": off"
        case .starting: symbol = "shield"; tip += ": starting"
        case .failed: symbol = "xmark.shield"; tip += ": stopped after an error"
        case .on:
            if results.isEmpty { symbol = "shield" }
            else if passCount == results.count { symbol = "checkmark.shield.fill" }
            else if passCount == 0 { symbol = "xmark.shield" }
            else { symbol = "exclamationmark.shield" }
            tip += results.isEmpty ? ": on" : ": on, \(passCount) of \(results.count) test sites open"
        }
        let img = NSImage(systemSymbolName: symbol, accessibilityDescription: tip)
        img?.isTemplate = true
        button.image = img
        button.toolTip = tip
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        func info(_ title: String, indent: Int = 0) {
            let i = NSMenuItem(title: title, action: nil, keyEquivalent: "")
            i.isEnabled = false
            i.indentationLevel = indent
            menu.addItem(i)
        }
        func action(_ title: String, _ sel: Selector, key: String = "", state: Bool? = nil) {
            let i = NSMenuItem(title: title, action: sel, keyEquivalent: key)
            i.target = self
            if let state { i.state = state ? .on : .off }
            menu.addItem(i)
        }

        switch phase {
        case .off: info("Bypass is off")
        case .starting: info("Starting…")
        case .failed(let m): info("Stopped: \(m.prefix(80))")
        case .on:
            if checking && results.isEmpty { info("Bypass is on, checking sites…") }
            else if results.isEmpty { info("Bypass is on") }
            else { info("Bypass is on: \(passCount) of \(results.count) test sites open\(checking ? " (checking…)" : "")") }
            for r in results {
                let mark = r.verdict == .pass ? "✓" : (r.verdict == .blocked ? "✗" : "–")
                let d = directResults.first { $0.host == r.host }
                var line = "\(mark)  \(r.host)"
                if r.verdict != .pass { line += ": \(r.detail)" }
                if let d, d.verdict == .pass { line += " (open without bypass too)" }
                info(line, indent: 1)
            }
            if let t = lastCheck {
                let f = RelativeDateTimeFormatter()
                info("Checked \(f.localizedString(for: t, relativeTo: Date()))", indent: 1)
            }
        }
        if let note { info(note) }
        menu.addItem(.separator())

        if phase == .on || phase == .starting { action("Turn Off", #selector(toggleAction), key: "t") }
        else { action("Turn On", #selector(toggleAction), key: "t") }
        let c = NSMenuItem(title: "Check Now", action: #selector(checkAction), keyEquivalent: "r")
        c.target = self
        c.isEnabled = phase == .on && !checking
        menu.addItem(c)
        menu.addItem(.separator())

        if Warp.installed {
            let st = Warp.status()
            let ep = Warp.endpointOverride()
            if let busy = warpBusy {
                info("WARP: \(busy)")
            } else {
                switch st {
                case "Connected"?: info("WARP: connected\(ep.map { " via \($0)" } ?? ""). All traffic goes through Cloudflare.")
                case "Connecting"?: info("WARP: trying to connect\(ep == nil ? " (its default addresses are blocked here)" : "")")
                case let s?: info("WARP: \(s.lowercased())")
                case nil: info("WARP: not answering")
                }
            }
            let busy = warpBusy != nil
            if st == "Connected" || st == "Connecting" {
                let i = NSMenuItem(title: "Disconnect WARP", action: #selector(warpDisconnect), keyEquivalent: "")
                i.target = self; i.isEnabled = !busy; menu.addItem(i)
            } else {
                let i = NSMenuItem(title: "Connect WARP", action: #selector(warpConnect), keyEquivalent: "")
                i.target = self; i.isEnabled = !busy; menu.addItem(i)
            }
            let f = NSMenuItem(title: "Find Working WARP Endpoint", action: #selector(warpFind), keyEquivalent: "")
            f.target = self; f.isEnabled = !busy; menu.addItem(f)
            menu.addItem(.separator())
        }

        info("Flags: \(settings.flags.count > 60 ? settings.flags.prefix(60) + "…" : settings.flags)")
        action("Edit Flags…", #selector(editFlags))
        action("Edit Test Sites…", #selector(editSites))
        action("Route Only Listed Domains", #selector(toggleOnlyRouted), state: settings.onlyRouted)
        action("Edit Routed Domains…", #selector(editRouted))
        menu.addItem(.separator())

        action("Open at Login", #selector(toggleLogin), state: SMAppService.mainApp.status == .enabled)
        action("Show Log", #selector(showLog))
        action("Quit Splitwire", #selector(quit), key: "q")
    }

    // MARK: Actions

    @objc func toggleAction() {
        if phase == .on || phase == .starting { turnOff() } else { turnOn() }
    }

    @objc func checkAction() { check(direct: true) }

    @objc func editFlags() {
        guard let text = prompt(title: "ciadpi flags",
                                info: "Passed to ciadpi after \"-i 127.0.0.1 -p <port>\". Run the bundled ciadpi with --help for the list. Leave empty to restore the default.",
                                value: settings.flags, multiline: false) else { return }
        let new = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let flags = new.isEmpty ? Defaults.flags : new
        // Validate with a throwaway ciadpi before touching the running one.
        let test = Engine(binary: ciadpiPath)
        test.logLines = false
        do {
            try test.start(flags: flags, port: freePort(from: 19600, excluding: [engine.port, pac.port]))
            test.stop()
        } catch {
            alert("Those flags were rejected", error.localizedDescription)
            return
        }
        settings.flags = flags
        applyChanges()
    }

    @objc func editSites() {
        guard let text = prompt(title: "Test sites",
                                info: "One per line. Checked through the bypass every 90 seconds. Use sites that are blocked on this network.",
                                value: settings.sites.joined(separator: "\n"), multiline: true) else { return }
        let list = text.split(whereSeparator: { $0 == "\n" || $0 == "," || $0 == " " }).compactMap { normalizeHost(String($0)) }
        settings.sites = list.isEmpty ? Defaults.sites : list
        results = []; directResults = []
        check(direct: false)
    }

    @objc func editRouted() {
        guard let text = prompt(title: "Routed domains",
                                info: "Used when \"Route Only Listed Domains\" is ticked. One per line; subdomains are included (gog.com also covers www.gog.com).",
                                value: settings.routed.joined(separator: "\n"), multiline: true) else { return }
        let list = text.split(whereSeparator: { $0 == "\n" || $0 == "," || $0 == " " }).compactMap { normalizeHost(String($0)) }
        settings.routed = list.isEmpty ? Defaults.routed : list
        applyChanges()
    }

    @objc func toggleOnlyRouted() {
        settings.onlyRouted.toggle()
        if phase == .on { applyPAC(socksPort: engine.port) }
    }

    @objc func toggleLogin() {
        let svc = SMAppService.mainApp
        do {
            if svc.status == .enabled { try svc.unregister() }
            else {
                try svc.register()
                if svc.status == .requiresApproval {
                    alert("Allow Splitwire in Login Items", "macOS wants you to switch it on in System Settings > General > Login Items.")
                    SMAppService.openSystemSettingsLoginItems()
                }
            }
        } catch {
            alert("Could not change Open at Login", error.localizedDescription)
        }
    }

    // MARK: WARP

    /// Connects with the current endpoint override; if there is none, or it doesn't connect
    /// within 14 s, searches for a working endpoint.
    @objc func warpConnect() {
        runWarp("connecting…") { progress in
            if Warp.endpointOverride() != nil {
                Warp.connect()
                if Warp.waitConnected(14) { return "connected" }
                Log.write("WARP did not connect with the saved endpoint; searching")
            }
            return self.search(progress)
        }
    }

    @objc func warpFind() {
        runWarp("finding an endpoint…") { progress in self.search(progress) }
    }

    @objc func warpDisconnect() {
        runWarp("disconnecting…") { _ in Warp.disconnect(); return nil }
    }

    private func search(_ progress: @escaping (String) -> Void) -> String? {
        let n = min(16, Warp.candidates.count)
        let ep = Warp.findEndpoint(maxTries: n) { i, ep in progress("trying \(ep) (\(i) of \(n))…") }
        return ep.map { "connected via \($0)" }
    }

    /// Runs a WARP job off the main thread, showing progress in the menu and the result in a notice.
    private func runWarp(_ start: String, _ job: @escaping (@escaping (String) -> Void) -> String?) {
        guard warpBusy == nil else { return }
        warpBusy = start
        let progress: (String) -> Void = { text in DispatchQueue.main.async { self.warpBusy = text } }
        DispatchQueue.global().async {
            let result = job(progress)
            DispatchQueue.main.async {
                self.warpBusy = nil
                if start.hasPrefix("disconnecting") { return }
                if let result {
                    if result == "connected" { Log.write("WARP connected with the saved endpoint") }
                    if self.phase == .on { self.check(direct: false) }
                } else {
                    self.alert("WARP could not connect",
                               "None of the WARP endpoints tried got through this network. It looks like the firewall blocks them by address; see Show Log for the list tried.")
                }
            }
        }
    }

    @objc func showLog() { NSWorkspace.shared.open(Log.url) }

    @objc func quit() { NSApp.terminate(nil) }

    // MARK: Dialogs

    func prompt(title: String, info: String, value: String, multiline: Bool) -> String? {
        NSApp.activate(ignoringOtherApps: true)
        let a = NSAlert()
        a.messageText = title
        a.informativeText = info
        a.addButton(withTitle: "Save")
        a.addButton(withTitle: "Cancel")
        if multiline {
            let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 380, height: 140))
            scroll.hasVerticalScroller = true
            scroll.borderType = .bezelBorder
            let tv = NSTextView(frame: scroll.bounds)
            tv.string = value
            tv.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
            tv.isAutomaticQuoteSubstitutionEnabled = false
            tv.autoresizingMask = [.width]
            scroll.documentView = tv
            a.accessoryView = scroll
            a.window.initialFirstResponder = tv
            return a.runModal() == .alertFirstButtonReturn ? tv.string : nil
        } else {
            let f = NSTextField(frame: NSRect(x: 0, y: 0, width: 520, height: 24))
            f.stringValue = value
            f.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
            a.accessoryView = f
            a.window.initialFirstResponder = f
            return a.runModal() == .alertFirstButtonReturn ? f.stringValue : nil
        }
    }

    func alert(_ title: String, _ text: String) {
        NSApp.activate(ignoringOtherApps: true)
        let a = NSAlert()
        a.messageText = title
        a.informativeText = text
        a.runModal()
    }
}

extension Phase {
    var isFailed: Bool { if case .failed = self { return true } else { return false } }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
