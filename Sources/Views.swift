import SwiftUI

// MARK: - Shared bits

extension Verdict {
    var color: Color {
        switch self {
        case .pass: return .green
        case .blocked: return .red
        case .unreachable: return .orange
        }
    }
    var symbol: String {
        switch self {
        case .pass: return "checkmark.circle.fill"
        case .blocked: return "xmark.circle.fill"
        case .unreachable: return "minus.circle.fill"
        }
    }
    var label: String {
        switch self {
        case .pass: return "Open"
        case .blocked: return "Blocked"
        case .unreachable: return "Unreachable"
        }
    }
}

extension AppModel {
    /// Menu bar symbol, shared by the status item and the popover header.
    var symbol: String {
        switch phase {
        case .off: return "shield.slash"
        case .starting, .stopping: return "shield"
        case .failed: return "xmark.shield"
        case .on:
            if results.isEmpty { return "shield" }
            if passCount == results.count { return "checkmark.shield.fill" }
            if passCount == 0 { return "xmark.shield" }
            return "exclamationmark.shield"
        }
    }

    var tint: Color {
        switch phase {
        case .off, .stopping: return .secondary
        case .starting: return .accentColor
        case .failed: return .red
        case .on:
            if results.isEmpty { return .accentColor }
            if passCount == results.count { return .green }
            if passCount == 0 { return .red }
            return .orange
        }
    }

    var headline: String {
        switch phase {
        case .off: return "Bypass is off"
        case .starting: return "Turning on…"
        case .stopping: return "Turning off…"
        case .failed: return "Stopped after an error"
        case .on: return "Bypass is on"
        }
    }

    var subline: String {
        switch phase {
        case .off: return "Traffic goes direct."
        case .starting, .stopping: return "Updating the proxy settings."
        case .failed: return "Proxy settings restored."
        case .on:
            if results.isEmpty { return checking ? "Checking the test sites…" : "Routing web traffic through ByeDPI." }
            return "\(passCount) of \(results.count) test sites open"
        }
    }

    var tooltip: String {
        switch phase {
        case .on where !results.isEmpty: return "Splitwire: on, \(passCount) of \(results.count) test sites open"
        default: return "Splitwire: \(headline.lowercased())"
        }
    }
}

struct SectionHeader<Trailing: View>: View {
    let title: String
    @ViewBuilder var trailing: Trailing
    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title.uppercased())
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(.secondary)
                .kerning(0.4)
            Spacer()
            trailing
        }
    }
}

struct Banner: View {
    let symbol: String
    let text: String
    let color: Color
    var action: (title: String, run: () -> Void)?
    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: symbol).foregroundStyle(color)
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if let action {
                Button(action.title, action: action.run).controlSize(.small)
            }
        }
        .padding(10)
        .background(color.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

struct FooterButton: View {
    let title: String
    let symbol: String
    var key: KeyEquivalent?
    let action: () -> Void
    @State private var hover = false
    var body: some View {
        let b = Button(action: action) {
            Label(title, systemImage: symbol)
                .labelStyle(.titleAndIcon)
                .font(.callout)
                .padding(.horizontal, 8).padding(.vertical, 5)
                .background(hover ? Color.primary.opacity(0.08) : .clear,
                            in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        if let key { b.keyboardShortcut(key, modifiers: .command) } else { b }
    }
}

// MARK: - Popover

struct PopoverView: View {
    @EnvironmentObject var m: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header.padding(16)
            if case .failed(let msg) = m.phase {
                Banner(symbol: "exclamationmark.triangle.fill", text: msg, color: .red,
                       action: ("Try Again", { m.retry() }))
                    .padding(.horizontal, 16).padding(.bottom, 12)
            }
            if let note = m.note, m.phase == .on {
                Banner(symbol: "info.circle.fill", text: note, color: .orange)
                    .padding(.horizontal, 16).padding(.bottom, 12)
            }
            Divider()
            sites.padding(16)
            if m.warpInstalled {
                Divider()
                WarpCard().padding(16)
            }
            Divider()
            footer.padding(.horizontal, 8).padding(.vertical, 6)
        }
        .frame(width: 360)
        .animation(.snappy(duration: 0.2), value: m.phase)
        .animation(.snappy(duration: 0.2), value: m.results.map(\.host))
    }

    private var header: some View {
        HStack(spacing: 12) {
            ZStack {
                Circle().fill(m.tint.opacity(0.15))
                Image(systemName: m.symbol)
                    .font(.system(size: 20, weight: .medium))
                    .foregroundStyle(m.tint)
                    .contentTransition(.symbolEffect(.replace))
            }
            .frame(width: 42, height: 42)
            VStack(alignment: .leading, spacing: 2) {
                Text(m.headline).font(.headline)
                Text(m.subline).font(.subheadline).foregroundStyle(.secondary)
                    .contentTransition(.numericText())
            }
            Spacer(minLength: 8)
            if m.busy { ProgressView().controlSize(.small) }
            Toggle("Bypass", isOn: Binding(get: { m.phase == .on || m.phase == .starting },
                                           set: { m.setOn($0) }))
                .toggleStyle(.switch)
                .labelsHidden()
                .disabled(m.busy)
                .help("Turn the bypass on or off (⌘T)")
        }
        .background {
            Button("") { m.toggle() }.keyboardShortcut("t").disabled(m.busy).opacity(0).allowsHitTesting(false)
        }
    }

    private var sites: some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHeader(title: "Test sites") {
                HStack(spacing: 8) {
                    if let t = m.lastCheck {
                        TimelineView(.periodic(from: .now, by: 15)) { ctx in
                            Text(ago(t, now: ctx.date)).font(.caption).foregroundStyle(.tertiary)
                        }
                    }
                    if m.checking {
                        ProgressView().controlSize(.mini)
                    } else {
                        Button { m.checkNow() } label: {
                            Image(systemName: "arrow.clockwise").font(.system(size: 11, weight: .semibold))
                        }
                        .buttonStyle(.borderless)
                        .keyboardShortcut("r")
                        .disabled(m.phase != .on)
                        .help("Check now, also without the bypass (⌘R)")
                    }
                }
            }
            ScrollView {
            VStack(spacing: 2) {
                if m.results.isEmpty {
                    ForEach(m.sites, id: \.self) { host in SiteRow(host: host, result: nil, direct: nil, pending: m.phase == .on || m.phase == .starting) }
                } else {
                    ForEach(m.results, id: \.host) { r in SiteRow(host: r.host, result: r, direct: m.directResult(r.host), pending: false) }
                }
            }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(height: min(CGFloat(max(m.results.isEmpty ? m.sites.count : m.results.count, 1)) * 28, 28 * 10))
            if m.phase == .off || m.phase.isFailed {
                Text("Turn the bypass on to check which of these open.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var footer: some View {
        HStack(spacing: 2) {
            FooterButton(title: "Settings…", symbol: "gearshape", key: ",") { m.openSettings() }
            FooterButton(title: "Log", symbol: "doc.text") { m.showLog() }
            Spacer()
            FooterButton(title: "Quit", symbol: "power", key: "q") { m.quit() }
        }
    }

    private func ago(_ t: Date, now: Date) -> String {
        let s = Int(now.timeIntervalSince(t))
        if s < 20 { return "just now" }
        if s < 60 { return "\(s / 10 * 10) s ago" }
        if s < 3600 { return "\(s / 60) min ago" }
        return "\(s / 3600) h ago"
    }
}

struct SiteRow: View {
    let host: String
    let result: SiteResult?
    let direct: SiteResult?
    let pending: Bool
    @State private var hover = false

    var body: some View {
        HStack(spacing: 8) {
            Group {
                if let result {
                    Image(systemName: result.verdict.symbol).foregroundStyle(result.verdict.color)
                } else if pending {
                    ProgressView().controlSize(.mini).frame(width: 14, height: 14)
                } else {
                    Image(systemName: "circle").foregroundStyle(.quaternary)
                }
            }
            .font(.system(size: 13))
            .frame(width: 16)
            Text(host)
                .font(.system(.callout, design: .default))
                .foregroundStyle(result == nil ? .secondary : .primary)
                .lineLimit(1).truncationMode(.middle)
            Spacer(minLength: 6)
            if let direct, direct.verdict == .pass {
                Text("open directly too")
                    .font(.caption2)
                    .padding(.horizontal, 5).padding(.vertical, 1)
                    .background(Color.secondary.opacity(0.15), in: Capsule())
                    .foregroundStyle(.secondary)
                    .help("This site also opened without the bypass, so it isn't blocked on this network.")
            }
            if let result, result.verdict != .pass {
                Text(shortDetail(result))
                    .font(.caption).foregroundStyle(result.verdict.color)
                    .lineLimit(1)
            }
        }
        .padding(.horizontal, 6).padding(.vertical, 4)
        .background(hover ? Color.primary.opacity(0.05) : .clear, in: RoundedRectangle(cornerRadius: 5))
        .onHover { hover = $0 }
        .help(result.map { "\($0.verdict.label): \($0.detail)" } ?? host)
    }

    private func shortDetail(_ r: SiteResult) -> String {
        switch r.detail {
        case "connection reset after the TLS hello": return "reset"
        case "no answer (timed out)": return "timed out"
        case "proxy could not connect (IP block or no network)": return "no route"
        default: return r.detail
        }
    }
}

struct WarpCard: View {
    @EnvironmentObject var m: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            SectionHeader(title: "Cloudflare WARP") { EmptyView() }
            HStack(spacing: 10) {
                Image(systemName: icon)
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(color)
                    .frame(width: 22)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title).font(.callout.weight(.medium))
                    Text(detail).font(.caption).foregroundStyle(.secondary)
                        .lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 6)
                if m.warpBusy != nil {
                    ProgressView().controlSize(.small)
                } else if connectedOrTrying {
                    Button("Disconnect") { m.warpDisconnect() }.controlSize(.small)
                } else {
                    Button("Connect") { m.warpConnect() }.controlSize(.small)
                        .buttonStyle(.borderedProminent)
                        .disabled(!m.warpLoaded)
                }
            }
            if let msg = m.warpMessage {
                Banner(symbol: "exclamationmark.triangle.fill", text: msg, color: .orange)
            }
            if m.warpBusy == nil {
                Button("Find a working endpoint") { m.warpFind() }
                    .buttonStyle(.link)
                    .font(.caption)
                    .help("Tries WARP endpoints over WireGuard until one connects. Can take a few minutes.")
            }
        }
    }

    private var connectedOrTrying: Bool { m.warpStatus == "Connected" || m.warpStatus == "Connecting" }

    private var icon: String {
        if m.warpBusy != nil { return "cloud" }
        switch m.warpStatus {
        case "Connected"?: return "checkmark.icloud.fill"
        case "Connecting"?: return "icloud.and.arrow.up"
        case nil where !m.warpLoaded: return "cloud"
        case nil: return "exclamationmark.icloud"
        default: return "icloud.slash"
        }
    }

    private var color: Color {
        if m.warpBusy != nil { return .accentColor }
        switch m.warpStatus {
        case "Connected"?: return .green
        case "Connecting"?: return .orange
        default: return .secondary
        }
    }

    private var title: String {
        if let busy = m.warpBusy { return busy }
        switch m.warpStatus {
        case "Connected"?: return "Connected"
        case "Connecting"?: return "Trying to connect"
        case let s?: return s
        case nil: return m.warpLoaded ? "Not answering" : "Checking…"
        }
    }

    private var detail: String {
        let ep = m.warpEndpoint.map { "via \($0)" }
        if m.warpBusy != nil { return "This can take a few minutes." }
        switch m.warpStatus {
        case "Connected"?: return [ep, "all traffic goes through Cloudflare"].compactMap { $0 }.joined(separator: ", ")
        case "Connecting"?: return m.warpEndpoint == nil ? "Its default addresses may be blocked here." : (ep ?? "")
        case nil: return m.warpLoaded ? "warp-cli did not answer." : ""
        default: return ep.map { "Endpoint override: \($0.dropFirst(4))" } ?? "Hides names and destinations from the network."
        }
    }
}

// MARK: - Settings window

/// The Settings window's panes; shown as toolbar tabs by an NSTabViewController.
enum SettingsPane: Int, CaseIterable {
    case general, sites, routed
    var title: String { ["General", "Test Sites", "Routed Domains"][rawValue] }
    var symbol: String { ["gearshape", "checklist", "list.bullet.indent"][rawValue] }
    var size: NSSize { NSSize(width: 540, height: self == .general ? 360 : 430) }

    @ViewBuilder func view(_ m: AppModel) -> some View {
        Group {
            switch self {
            case .general: GeneralPane()
            case .sites:
                ListPane(info: "Checked through the bypass every 90 seconds. Use sites that are blocked on this network. One per line.",
                         defaults: Defaults.sites, key: \.sites, save: { m.saveSites($0) })
            case .routed:
                ListPane(info: "Used when routing is set to “Only listed domains”. One per line; subdomains are included (gog.com also covers www.gog.com).",
                         defaults: Defaults.routed, key: \.routed, save: { m.saveRouted($0) })
            }
        }
        .frame(width: size.width, height: size.height)
        .environmentObject(m)
    }
}

struct GeneralPane: View {
    @EnvironmentObject var m: AppModel
    @State private var flags = ""
    @State private var loaded = false

    var body: some View {
        Form {
            Section {
                Toggle("Open at Login", isOn: Binding(get: { m.loginEnabled }, set: { m.setLogin($0) }))
                if let msg = m.loginMessage {
                    Text(msg).font(.caption).foregroundStyle(.orange)
                } else {
                    Text("If the bypass was on when you quit, it turns back on at login.")
                        .font(.caption).foregroundStyle(.secondary)
                }
            }

            Section {
                Picker("Route through ByeDPI", selection: Binding(get: { m.onlyRouted }, set: { m.setOnlyRouted($0) })) {
                    Text("All web traffic").tag(false)
                    Text("Only listed domains (\(m.routed.count))").tag(true)
                }
                .pickerStyle(.radioGroup)
                Text(m.onlyRouted ? "Everything else goes direct. Edit the list under Routed Domains."
                                  : "Unlisted blocked sites work too. Local and private addresses always go direct.")
                    .font(.caption).foregroundStyle(.secondary)
            }

            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Text("ByeDPI flags").font(.headline)
                    PlainTextEditor(text: $flags)
                        .frame(height: 58)
                        .modifier(EditorBox())
                    HStack(spacing: 8) {
                        if m.validatingFlags {
                            ProgressView().controlSize(.small)
                            Text("Testing the flags…").font(.caption).foregroundStyle(.secondary)
                        } else if let err = m.flagsError {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                            Text(err).font(.caption).foregroundStyle(.red).lineLimit(3)
                                .fixedSize(horizontal: false, vertical: true)
                        } else {
                            Text("Added after “-i 127.0.0.1 -p <port>”. New flags are test-run before use.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Button("Default") { flags = Defaults.flags }
                            .disabled(flags == Defaults.flags || m.validatingFlags)
                        Button("Apply") { m.saveFlags(flags) }
                            .keyboardShortcut("s")
                            .disabled(!dirty || m.validatingFlags)
                    }
                }
            }
        }
        .formStyle(.grouped)
        .onAppear { if !loaded { flags = m.flags; loaded = true } }
        .onChange(of: m.flags) { _, new in flags = new }
        .onChange(of: flags) { old, _ in if loaded && !old.isEmpty { m.flagsError = nil } }
    }

    private var dirty: Bool {
        let t = flags.trimmingCharacters(in: .whitespacesAndNewlines)
        return (t.isEmpty ? Defaults.flags : t) != m.flags
    }
}

struct ListPane: View {
    @EnvironmentObject var m: AppModel
    let info: String
    let defaults: [String]
    /// Read live from the model: the Settings window is reused, so a captured copy would go stale.
    let key: KeyPath<AppModel, [String]>
    let save: (String) -> Void
    private var value: [String] { m[keyPath: key] }
    @State private var text = ""
    @State private var loaded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(info).font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            PlainTextEditor(text: $text)
                .modifier(EditorBox())
            HStack {
                Text("\(count) \(count == 1 ? "entry" : "entries")").font(.caption).foregroundStyle(.secondary)
                Spacer()
                Button("Restore Defaults") { text = defaults.joined(separator: "\n") }
                    .disabled(lines == defaults)
                Button("Revert") { text = value.joined(separator: "\n") }
                    .disabled(!dirty)
                Button("Save") { save(text) }
                    .keyboardShortcut("s")
                    .disabled(!dirty)
            }
        }
        .padding(20)
        .onAppear { if !loaded { text = value.joined(separator: "\n"); loaded = true } }
        .onChange(of: value) { _, new in text = new.joined(separator: "\n") }
    }

    private var lines: [String] {
        text.split(whereSeparator: { $0 == "\n" || $0 == "," || $0 == " " }).compactMap { normalizeHost(String($0)) }
    }
    private var count: Int { lines.count }
    private var dirty: Bool { lines != value }
}

// MARK: - Plain text editor

/// NSTextView with every automatic substitution off: smart dashes would turn "--tlsrec"
/// into "—tlsrec", and smart quotes or autocorrect would mangle flags and host names.
struct PlainTextEditor: NSViewRepresentable {
    @Binding var text: String

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.borderType = .noBorder
        scroll.drawsBackground = false
        scroll.autohidesScrollers = true
        let tv = scroll.documentView as! NSTextView
        tv.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        tv.isRichText = false
        tv.allowsUndo = true
        tv.drawsBackground = false
        tv.isAutomaticQuoteSubstitutionEnabled = false
        tv.isAutomaticDashSubstitutionEnabled = false
        tv.isAutomaticTextReplacementEnabled = false
        tv.isAutomaticSpellingCorrectionEnabled = false
        tv.isAutomaticLinkDetectionEnabled = false
        tv.isAutomaticDataDetectionEnabled = false
        tv.isContinuousSpellCheckingEnabled = false
        tv.isGrammarCheckingEnabled = false
        tv.smartInsertDeleteEnabled = false
        tv.textContainerInset = NSSize(width: 4, height: 6)
        tv.string = text
        tv.delegate = context.coordinator
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.parent = self
        guard let tv = scroll.documentView as? NSTextView, tv.string != text else { return }
        tv.string = text
    }

    final class Coordinator: NSObject, NSTextViewDelegate {
        var parent: PlainTextEditor
        init(_ p: PlainTextEditor) { parent = p }
        func textDidChange(_ n: Notification) {
            guard let tv = n.object as? NSTextView else { return }
            parent.text = tv.string
        }
    }
}

struct EditorBox: ViewModifier {
    func body(content: Content) -> some View {
        content
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 6))
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.secondary.opacity(0.3)))
    }
}
