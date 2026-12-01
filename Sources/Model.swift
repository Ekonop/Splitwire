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
    /// Used only with "Only listed domains". Subdomains are included.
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

/// UserDefaults-backed settings. UserDefaults is thread-safe; `owned` is only ever
/// read-modified-written on the controller's work queue.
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

/// One line, single spaces; empty means the default. A Return in the flags box
/// shouldn't end up in the stored flags.
func normalizeFlags(_ text: String) -> String {
    let t = text.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
    return t.isEmpty ? Defaults.flags : t
}

// MARK: - UI state

enum Phase: Equatable {
    case off, starting, stopping, on, failed(String)
    var isFailed: Bool { if case .failed = self { return true } else { return false } }
}

/// Everything the popover and Settings window show. Main thread only. The views call the
/// intent methods at the bottom, which forward to the controller (nil in snapshot mode).
enum WarpGet: Equatable {
    case idle
    /// Percent done.
    case downloading(Int)
    /// Cloudflare's installer is open; Splitwire notices when warp-cli appears.
    case opened
}

final class AppModel: ObservableObject {
    @Published var phase: Phase = .off
    /// What the user asked for; the switch shows this while a change is being applied.
    @Published var wantOn = false
    /// Number of on/off/apply jobs queued or running.
    @Published var pending = 0
    /// SOCKS port of the running ciadpi, when on.
    @Published var activePort: Int?
    /// Bumped each time the bypass comes on, so a late check from an earlier session is ignored.
    var session = 0
    @Published var results: [SiteResult] = []
    @Published var lastCheck: Date?
    @Published var checking = false
    @Published var note: String?

    @Published var warpInstalled = Warp.installed
    @Published var warpStatus: String?
    @Published var warpEndpoint: String?
    @Published var warpLoaded = false
    @Published var warpBusy: String?
    @Published var warpMessage: String?
    /// "Get Cloudflare WARP": downloading its installer, or the installer was opened.
    @Published var warpGet: WarpGet = .idle

    @Published var flags = Defaults.flags
    @Published var sites = Defaults.sites
    @Published var routed = Defaults.routed
    @Published var onlyRouted = false
    @Published var loginEnabled = false
    @Published var loginMessage: String?
    @Published var validatingFlags = false
    @Published var flagsError: String?

    weak var controller: Controller?

    var busy: Bool { pending > 0 }
    var passCount: Int { results.filter { $0.verdict == .pass }.count }

    /// WARP is connected (warp-cli says so).
    var warpOn: Bool { warpStatus == "Connected" }
    /// WARP's switch position: on while connected, connecting, or a connect job runs.
    var warpWanted: Bool {
        if let busy = warpBusy { return busy != Controller.disconnecting }
        return warpStatus == "Connected" || warpStatus == "Connecting"
    }
    /// Test sites are checked through the bypass when it's on, else directly while WARP is on.
    var checkable: Bool { phase == .on || warpOn }

    // Intents
    func setOn(_ on: Bool) { controller?.setWanted(on) }
    func toggle() { setOn(!(phase == .on || phase == .starting)) }
    func retry() { controller?.setWanted(true) }
    func checkNow() { controller?.check() }
    func setWarp(_ on: Bool) { on ? controller?.warpConnect() : controller?.warpDisconnect() }
    func toggleWarp() { setWarp(!warpWanted) }
    func getWarp() { controller?.getWarp() }
    func warpFind() { controller?.warpFind() }
    func saveFlags(_ text: String) { controller?.saveFlags(text) }
    func saveSites(_ text: String) { controller?.saveSites(text) }
    func saveRouted(_ text: String) { controller?.saveRouted(text) }
    func setOnlyRouted(_ on: Bool) { controller?.setOnlyRouted(on) }
    func setLogin(_ on: Bool) { controller?.setLogin(on) }
    func openSettings() { controller?.openSettings?() }
    func showLog() { controller?.showLog() }
    func quit() { controller?.quit() }
}
