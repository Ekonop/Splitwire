import AppKit
import ServiceManagement

/// Owns ciadpi, the PAC server and the system proxy settings.
///
/// Threading: every step that touches ciadpi or `networksetup` runs on the serial `work`
/// queue, so the main thread (and the UI) never waits on them. Jobs on `work` don't
/// remember what the user clicked; they read `settings.wantOn` when they run and bring
/// the system to that state ("reconcile"), so fast toggling always settles correctly.
/// Results go back to the model with `DispatchQueue.main.async`, in queue order.
/// `work` never waits on main, so main may `work.sync` (only done at quit).
///
/// The two safety orderings live inside single jobs: `owned` is written before any
/// proxy setting changes, and shutdown is PAC to DIRECT, then restore, then stop ciadpi.
final class Controller {
    let model: AppModel
    let settings = Settings()
    let pac = PACServer()
    let work = DispatchQueue(label: "splitwire.work", qos: .userInitiated)
    let engine: Engine
    let ciadpiPath: String
    /// Set by the app delegate.
    var openSettings: (() -> Void)?

    /// Set on main at quit, before waiting on `work`, so queued jobs skip their work.
    private let termLock = NSLock()
    private var _terminating = false
    private var terminating: Bool {
        get { termLock.lock(); defer { termLock.unlock() }; return _terminating }
        set { termLock.lock(); _terminating = newValue; termLock.unlock() }
    }

    static let disconnecting = "Disconnecting…"

    // main only
    private var checkTimer: Timer?
    private var warpTimer: Timer?
    private var warpBackgroundTimer: Timer?
    private var warpRefreshing = false

    init(model: AppModel) {
        self.model = model
        ciadpiPath = Bundle.main.resourceURL!.appendingPathComponent("ciadpi").path
        engine = Engine(binary: ciadpiPath, queue: work)
        model.controller = self
    }

    // MARK: Launch / quit (main)

    func launch() {
        engine.onUnexpectedExit = { [weak self] msg in self?.engineDied(msg) }
        pac.onFailure = { [weak self] msg in self?.work.async { self?.pacFailed(msg) } }
        do { try pac.start(preferredPort: Defaults.pacPort) }
        catch {
            Log.write("PAC server failed: \(error)")
            pac.recordFailure("the proxy auto-config server could not start: \(error.localizedDescription)")
        }
        pac.update(socksPort: nil, domains: [])

        model.flags = settings.flags
        model.sites = settings.sites
        model.routed = settings.routed
        model.onlyRouted = settings.onlyRouted
        refreshLogin()

        work.async { self.recoverFromCrash() }
        if settings.wantOn { setWanted(true) }

        NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.didWakeNotification, object: nil, queue: .main) { [weak self] _ in
            DispatchQueue.main.asyncAfter(deadline: .now() + 8) { self?.check() }
        }
        checkTimer = Timer.scheduledTimer(withTimeInterval: 90, repeats: true) { [weak self] _ in
            self?.check()
        }
        // WARP is the main switch, so the menu bar icon follows it even with the panel closed.
        warpBackgroundTimer = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in
            self?.refreshWarp(endpoint: false)
        }
        refreshWarp()
        // The installer "Get Cloudflare WARP" downloaded (about 180 MB) isn't needed once WARP is there.
        if model.warpInstalled { try? FileManager.default.removeItem(at: Warp.cachedInstaller) }
    }

    /// Restores everything before the app exits. Blocks until queued work is done.
    func terminate() {
        terminating = true
        work.sync { shutdownBypass() }
    }

    // MARK: On / off

    /// Main. Records what the user wants and queues a job to make it so.
    func setWanted(_ on: Bool) {
        settings.wantOn = on
        model.wantOn = on
        if on {
            model.phase = .starting
            model.note = nil
            model.results = []
        } else {
            model.phase = .stopping
        }
        enqueue { self.reconcile() }
    }

    /// Main. Runs `job` on `work`, keeping `model.pending` up to date for the spinner.
    private func enqueue(_ job: @escaping () -> Void) {
        model.pending += 1
        work.async {
            job()
            DispatchQueue.main.async { self.model.pending -= 1 }
        }
    }

    /// Work. Brings ciadpi and the proxy settings to `settings.wantOn`.
    private func reconcile() {
        guard !terminating else { return }
        if settings.wantOn {
            if !engine.isRunning { startBypass() }
            else if engine.flags != settings.flags { restartInPlace() }
            else { publish(.on, note: vpnNote()) }
        } else {
            shutdownBypass()
            publish(.off)
        }
    }

    /// Work. Undo whatever an earlier run left behind if it was killed or crashed.
    private func recoverFromCrash() {
        Engine.killOrphans(binary: ciadpiPath)
        guard !settings.owned.isEmpty else { return }
        Log.write("restoring proxy settings left by an earlier run")
        restoreOwned()
    }

    /// Work.
    private func startBypass() {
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
        let url = pac.url
        var failedServices: [String] = []
        for s in services where !terminating && !SystemProxy.set(s, url: url) { failedServices.append(s) }
        if !failedServices.isEmpty { Log.write("could not set proxy on: \(failedServices.joined(separator: ", "))") }
        Log.write("proxy auto-config set on: \(services.joined(separator: ", "))")

        // ciadpi may have died while the settings were being changed.
        guard engine.isRunning else { fail("ciadpi stopped while starting"); return }
        publish(.on, note: vpnNote())
    }

    /// Work. New flags on the running bypass: restart ciadpi on the same port, keeping the
    /// proxy settings. Earlier check results describe the old flags, so they are dropped.
    private func restartInPlace() {
        let port = engine.port
        do {
            try engine.start(flags: settings.flags, port: port)
            Log.write("ciadpi restarted with: \(settings.flags)")
            applyPAC(socksPort: port)
            publish(.on, note: vpnNote(), fresh: true)
        } catch { fail(error.localizedDescription) }
    }

    /// Work.
    private func vpnNote() -> String? {
        guard let iface = SystemProxy.defaultInterface(), iface.hasPrefix("utun") else { return nil }
        return "A VPN carries all traffic (\(iface)), so the bypass may not apply."
    }

    /// Work. PAC to DIRECT first, then settings back, then the engine: never a moment where
    /// macOS is pointed at a dead proxy.
    private func shutdownBypass() {
        pac.update(socksPort: nil, domains: [])
        restoreOwned()
        let wasRunning = engine.isRunning
        engine.stop()   // also when ciadpi already died, so its exit isn't reported as a failure
        if wasRunning { Log.write("ciadpi stopped") }
    }

    /// Work. Puts every service we changed back; keeps the ones that failed for next time.
    private func restoreOwned() {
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

    /// Work. Updates the PAC script; when it changed and the bypass is on, points the
    /// services at the new versioned URL so nothing keeps using a cached copy.
    private func applyPAC(socksPort: Int?) {
        let domains = settings.onlyRouted ? settings.routed : []
        guard pac.update(socksPort: socksPort, domains: domains), socksPort != nil else { return }
        let url = pac.url
        for s in settings.owned.keys where !SystemProxy.set(s, url: url) {
            Log.write("could not update proxy auto-config on \(s)")
        }
    }

    /// Work.
    private func fail(_ msg: String) {
        Log.write("error: \(msg)")
        shutdownBypass()
        publish(.failed(msg))
    }

    /// Work (Engine calls it there).
    private func engineDied(_ msg: String) {
        guard !terminating else { return }
        Log.write(msg)
        fail(msg)
    }

    /// Work.
    private func pacFailed(_ msg: String) {
        guard !terminating, engine.isRunning else { Log.write(msg); return }
        fail(msg)
    }

    /// Work. Sends the new phase to the UI; starts a check when it's on. `fresh` means
    /// ciadpi was restarted, so earlier results (and any check in flight) no longer apply.
    private func publish(_ phase: Phase, note: String? = nil, fresh: Bool = false) {
        let port = phase == .on ? engine.port : nil
        DispatchQueue.main.async {
            let m = self.model
            let wasOn = m.phase == .on
            if phase == .on && (fresh || !wasOn || m.activePort != port) {
                m.session += 1
                m.results = []
            }
            m.phase = phase
            m.activePort = port
            if phase == .on {
                m.note = note
                if m.results.isEmpty { self.check() }
            } else {
                if phase == .off { m.note = nil }
                // The bypass's results no longer apply; with WARP on, check through WARP instead.
                if wasOn || !m.warpOn { self.resetChecks() }
            }
        }
    }

    // MARK: Health check (main)

    /// Main. Drops the results (a new session) and checks again if anything is on.
    private func resetChecks() {
        let m = model
        m.session += 1
        m.results = []
        m.lastCheck = nil
        check()
    }

    /// Probes the test sites through the bypass when it's on, otherwise directly while WARP
    /// is connected (then this Mac's traffic goes through WARP). Never directly *as well*:
    /// a blocked hello sent in the clear makes some filters block that server for a while,
    /// which broke the bypass's own probes and real traffic to it.
    func check() {
        let m = model
        guard m.checkable, !m.checking else { return }
        let port = m.phase == .on ? m.activePort : nil
        if m.phase == .on && port == nil { return }
        m.checking = true
        let session = m.session
        let sites = settings.sites
        let pacURL = pac.url
        DispatchQueue.global(qos: .userInitiated).async {
            // Is macOS actually being told to use the proxy? (Fetch the PAC as macOS would.)
            let pacOK = port.map { run("/usr/bin/curl", ["-s", "--max-time", "3", pacURL]).out.contains("127.0.0.1:\($0)") } ?? true
            let via = probeAll(sites, socksPort: port)
            DispatchQueue.main.async {
                m.checking = false
                // A check from an earlier session says nothing about this one.
                guard m.checkable, m.session == session else {
                    if m.checkable, m.results.isEmpty { self.check() }
                    return
                }
                if let port, !pacOK {
                    self.work.async {
                        guard !self.terminating, self.engine.isRunning, self.engine.port == port else { return }
                        // Look again here: an off/on since the check makes the first look stale.
                        let url = self.pac.url
                        if run("/usr/bin/curl", ["-s", "--max-time", "3", url]).out.contains("127.0.0.1:\(port)") { return }
                        self.fail("the proxy auto-config file is not being served")
                    }
                    return
                }
                m.results = via
                m.lastCheck = Date()
                Log.write("check: " + via.map { "\($0.host)=\($0.verdict)" }.joined(separator: " "))
            }
        }
    }

    // MARK: Settings (main)

    func saveFlags(_ text: String) {
        let flags = normalizeFlags(text)
        model.flagsError = nil
        model.validatingFlags = true
        // Validate with a throwaway ciadpi, never the running one. On `work`, so picking
        // its port can't race a turn-on.
        work.async {
            let test = Engine(binary: self.ciadpiPath, queue: self.work)
            test.logLines = false
            var error: String?
            do {
                let busy: Set<Int> = self.engine.isRunning ? [self.engine.port, self.pac.port] : [self.pac.port]
                try test.start(flags: flags, port: freePort(from: 19600, excluding: busy))
                test.stop()
            } catch let e { error = e.localizedDescription }
            // Stored here, on `work`, so any turn-on queued behind this job already uses them.
            if error == nil { self.settings.flags = flags }
            DispatchQueue.main.async {
                self.model.validatingFlags = false
                if let error { self.model.flagsError = error; return }
                self.model.flags = flags
                self.restartEngine()
            }
        }
    }

    func saveSites(_ text: String) {
        let list = parseHosts(text)
        settings.sites = list.isEmpty ? Defaults.sites : list
        model.sites = settings.sites
        resetChecks()   // a check in flight was for the old list
    }

    func saveRouted(_ text: String) {
        let list = parseHosts(text)
        settings.routed = list.isEmpty ? Defaults.routed : list
        model.routed = settings.routed
        updateRouting()
    }

    func setOnlyRouted(_ on: Bool) {
        settings.onlyRouted = on
        model.onlyRouted = on
        updateRouting()
    }

    private func parseHosts(_ text: String) -> [String] {
        var seen = Set<String>()
        return text.split(whereSeparator: { $0 == "\n" || $0 == "," || $0 == " " })
            .compactMap { normalizeHost(String($0)) }
            .filter { seen.insert($0).inserted }
    }

    private func updateRouting() {
        enqueue {
            guard self.engine.isRunning else { return }
            self.applyPAC(socksPort: self.engine.port)
        }
    }

    /// New flags: reconcile restarts ciadpi in place when it runs with other flags (or turns
    /// on after a failure).
    private func restartEngine() {
        guard model.wantOn else { return }
        if model.phase != .on { setWanted(true); return }
        enqueue { self.reconcile() }
    }

    // MARK: Open at Login (main)

    func refreshLogin() {
        model.loginEnabled = SMAppService.mainApp.status == .enabled
        if SMAppService.mainApp.status == .requiresApproval {
            model.loginMessage = "Waiting for approval in System Settings > General > Login Items."
        } else if model.loginMessage?.hasPrefix("Waiting") == true {
            model.loginMessage = nil
        }
    }

    func setLogin(_ on: Bool) {
        let svc = SMAppService.mainApp
        model.loginMessage = nil
        do {
            if on {
                try svc.register()
                if svc.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
            } else {
                try svc.unregister()
            }
        } catch {
            model.loginMessage = "Could not change it: \(error.localizedDescription)"
        }
        refreshLogin()
    }

    // MARK: Getting WARP

    private var warpDownload: URLSessionDownloadTask?
    private var warpDownloadProgress: NSKeyValueObservation?
    /// The downloaded installer, so "Open the Installer Again" doesn't download it twice.
    private var warpPkg: URL?

    /// "Get Cloudflare WARP": downloads Cloudflare's installer, checks it is signed by
    /// Cloudflare, keeps it in Splitwire's caches folder (not Downloads, which would make macOS
    /// ask for access), and opens it. The installer asks for the password; WARP then asks
    /// the user to accept its terms in its own app (Splitwire never does that for them). If the
    /// download fails (Cloudflare's sites may be blocked here), opens WARP's page instead.
    func getWarp() {
        guard !model.warpInstalled, warpDownload == nil else { return }
        model.warpMessage = nil
        if model.warpGet == .opened, let pkg = warpPkg, FileManager.default.fileExists(atPath: pkg.path) {
            NSWorkspace.shared.open(pkg)
            return
        }
        model.warpGet = .downloading(0)
        Log.write("downloading Cloudflare WARP from \(Warp.downloadURL.absoluteString)")
        let task = URLSession.shared.downloadTask(with: Warp.downloadURL) { [weak self] tmp, response, error in
            // The temporary file is deleted when this returns: move it now, off the main thread.
            let result = Controller.keepWarpInstaller(tmp, response, error)
            DispatchQueue.main.async { self?.warpDownloaded(result) }
        }
        warpDownloadProgress = task.progress.observe(\.fractionCompleted) { [weak self] progress, _ in
            let percent = Int(progress.fractionCompleted * 100)
            DispatchQueue.main.async {
                guard let self, self.warpDownload != nil, self.model.warpGet != .downloading(percent) else { return }
                self.model.warpGet = .downloading(percent)
            }
        }
        warpDownload = task
        task.resume()
    }

    /// The checked installer in the caches folder, or why not.
    private static func keepWarpInstaller(_ tmp: URL?, _ response: URLResponse?, _ error: Error?) -> Result<URL, WarpGetError> {
        if let error { return .failure(WarpGetError(error.localizedDescription)) }
        guard let tmp, let http = response as? HTTPURLResponse else { return .failure(WarpGetError("no answer")) }
        guard http.statusCode == 200 else { return .failure(WarpGetError("HTTP \(http.statusCode)")) }
        // A network's block page or captive portal also answers 200: only keep what Cloudflare
        // signed. Checked before anything is moved or replaced.
        guard Warp.signedByCloudflare(pkg: tmp.path) else {
            return .failure(WarpGetError("what came back isn't Cloudflare's installer; the network may have replaced it"))
        }
        let fm = FileManager.default
        let dest = Warp.cachedInstaller
        do {
            try fm.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? fm.removeItem(at: dest)
            try fm.moveItem(at: tmp, to: dest)
        } catch {
            return .failure(WarpGetError("could not save it: \(error.localizedDescription)"))
        }
        return .success(dest)
    }

    private func warpDownloaded(_ result: Result<URL, WarpGetError>) {
        warpDownload = nil
        warpDownloadProgress = nil
        // WARP turned up another way while this downloaded: nothing to open or report.
        guard !model.warpInstalled else { return }
        switch result {
        case .success(let pkg):
            Log.write("WARP installer saved to \(pkg.path); opening it")
            warpPkg = pkg
            model.warpGet = .opened
            NSWorkspace.shared.open(pkg)
        case .failure(let why):
            Log.write("WARP download failed: \(why.text)")
            model.warpGet = .idle
            model.warpMessage = "Couldn't download WARP (\(why.text)). Its page is open in your browser instead. If that doesn't load either, this network blocks Cloudflare: download WARP once on your phone's hotspot."
            NSWorkspace.shared.open(Warp.pageURL)
        }
    }

    // MARK: WARP (main; jobs on a global queue, never on `work`)

    /// Reads WARP's state off the main thread. The endpoint override only changes when we
    /// change it (or the user does in a terminal), so it is read on open and after actions.
    func refreshWarp(endpoint: Bool = true) {
        if !model.warpInstalled {
            // It may have been installed since (for example from the panel's button).
            guard Warp.installed else { return }
            Log.write("Cloudflare WARP found")
            warpDownload?.cancel()
            model.warpInstalled = true
            model.warpGet = .idle
            model.warpMessage = nil
        }
        guard !warpRefreshing else { return }
        warpRefreshing = true
        DispatchQueue.global(qos: .userInitiated).async {
            let st = Warp.status()
            let ep = endpoint ? Warp.endpointOverride() : nil
            DispatchQueue.main.async {
                let m = self.model
                self.warpRefreshing = false
                let wasOn = m.warpOn
                let wasConnected = m.warpStatus == "Connected"
                m.warpStatus = st
                if endpoint { m.warpEndpoint = ep }
                m.warpLoaded = true
                // Without the bypass, the checks go through WARP: start over when it comes or goes.
                if m.warpOn != wasOn, m.phase != .on { self.resetChecks() }
                // Connected, so Cloudflare is reachable: the time to get a fresh WARP a WireGuard key.
                if st == "Connected", !wasConnected, m.warpBusy == nil {
                    DispatchQueue.global(qos: .utility).async {
                        guard Warp.setupRekeyNeeded() != nil else { return }
                        DispatchQueue.main.async {
                            self.runWarp("Getting WARP a WireGuard key…") { progress in self.rekeyIfFresh(progress) }
                        }
                    }
                }
            }
        }
    }

    /// Polls WARP while the popover is open so its state is live.
    func popoverVisible(_ visible: Bool) {
        warpTimer?.invalidate()
        warpTimer = nil
        refreshLogin()
        guard visible else { return }
        refreshWarp()
        warpTimer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { [weak self] _ in self?.refreshWarp(endpoint: false) }
    }

    /// Connects as WARP is set up (the saved endpoint override, or WARP's own addresses); if
    /// that doesn't connect within 14 s, searches for a working endpoint. Trying WARP's own
    /// addresses first means an open network never gets the override.
    func warpConnect() {
        runWarp("Connecting…") { progress in self.connectJob(progress) }
    }

    /// nil when WARP connected, else what to tell the user.
    private func connectJob(_ progress: @escaping (String) -> Void) -> String? {
        // Set to WireGuard (by an earlier search) with a MASQUE key, WARP dials MASQUE and
        // can't get through where the search found WireGuard was needed. Re-key now: on a
        // network that reaches Cloudflare (a hotspot) this succeeds, even though there the
        // plain connect below would work over MASQUE and no search would run. A WARP still on
        // MASQUE is left as it is.
        var noKey: String?
        if Warp.protocolIsWireGuard {
            noKey = Warp.ensureWireGuardKey(progress: progress)
            progress("Connecting…")
        }
        let how = Warp.endpointOverride() == nil ? "on its own addresses" : "with the saved endpoint"
        if let error = Warp.connect() { return error }
        let started = Date()
        if Warp.waitConnected(14) {
            Log.write("WARP connected \(how) after \(String(format: "%.1f", Date().timeIntervalSince(started))) s")
            return self.rekeyIfFresh(progress)
        }
        if let noKey {
            // Without a WireGuard key every endpoint fails the same way.
            Log.write("WARP did not connect and has no WireGuard key; not searching")
            Warp.disconnect() // not left dialing MASQUE at addresses that don't answer
            return noKey
        }
        Log.write("WARP did not connect \(how); searching")
        return self.search(progress)
    }

    static let reconnectFailed = "WARP didn't reconnect after Splitwire tried to get it a WireGuard key. Turn it on again; Show Log has the details."

    /// WARP has just connected, so Cloudflare is reachable: if it's a free WARP on Cloudflare's
    /// default protocol with a MASQUE key, get it a WireGuard key now (`Warp.setupRekey`) and
    /// connect again. Saves a second trip to a hotspot later on a network that only lets
    /// WireGuard through. If WireGuard then doesn't connect here, puts MASQUE back. nil if WARP ends
    /// connected, else what to tell the user.
    private func rekeyIfFresh(_ progress: @escaping (String) -> Void) -> String? {
        guard let id = Warp.setupRekeyNeeded() else { return nil }
        let rekeyedFrom = Warp.setupRekey(id, progress: progress)
        if Warp.status() == "Connected" { return nil } // nothing was done after all
        progress("Reconnecting…")
        if Warp.connect() != nil { return Controller.reconnectFailed }
        if Warp.waitConnected(30) { Log.write("WARP connected again \(rekeyedFrom != nil ? "over WireGuard" : "as before")"); return nil }
        guard let before = rekeyedFrom else { return Controller.reconnectFailed }
        // No endpoint search here: Splitwire started this, not the user, and on this network
        // MASQUE works, so put that back rather than spend minutes.
        progress("Going back to MASQUE…")
        Warp.undoSetupRekey(before)
        if Warp.connect() != nil { return Controller.reconnectFailed }
        return Warp.waitConnected(30) ? nil : Controller.reconnectFailed
    }

    func warpFind() {
        runWarp("Finding an endpoint…") { progress in self.search(progress) }
    }

    func warpDisconnect() {
        runWarp(Controller.disconnecting) { _ in Warp.disconnect(); return nil }
    }

    /// nil when an endpoint got through, else what to tell the user.
    private func search(_ progress: @escaping (String) -> Void) -> String? {
        // The search uses WireGuard: without a WireGuard key no endpoint can work.
        if let noKey = Warp.ensureWireGuardKey(progress: progress) { return noKey }
        let n = min(16, Warp.candidates.count)
        switch Warp.findEndpoint(maxTries: n, progress: { i, ep in progress("Trying \(ep) (\(i) of \(n))…") }) {
        case .success: return nil
        case .failure(let e): return e.message
        }
    }

    /// Runs a WARP job off the main thread; `job` returns nil on success, else the message to show.
    private func runWarp(_ start: String, _ job: @escaping (@escaping (String) -> Void) -> String?) {
        guard model.warpBusy == nil else { return }
        model.warpBusy = start
        model.warpMessage = nil
        let progress: (String) -> Void = { text in DispatchQueue.main.async { self.model.warpBusy = text } }
        DispatchQueue.global(qos: .userInitiated).async {
            let error = job(progress)
            DispatchQueue.main.async {
                self.model.warpBusy = nil
                self.refreshWarp()
                self.model.warpMessage = error
            }
        }
    }

    // MARK: Misc (main)

    func showLog() { NSWorkspace.shared.open(Log.url) }
    func quit() { NSApp.terminate(nil) }
}

struct WarpGetError: Error {
    let text: String
    /// Fits inside parentheses mid-sentence: "Couldn't download WARP (the request timed out)."
    init(_ text: String) {
        var t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        while t.hasSuffix(".") { t.removeLast() }
        self.text = t.prefix(1).lowercased() + t.dropFirst()
    }
}
