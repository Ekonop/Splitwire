import AppKit
import SwiftUI

/// The Splitwire mark: a shield with a forked "split wire" cut out, on a 24-unit grid. Same
/// shape as the app icon (brand/make_icons.py), Android's vector and the Windows icons.
enum Brand {
    enum Style { case filled, outline, alert }

    /// The shield outline, in 24-unit coordinates with y pointing down.
    static func shield(in r: CGRect) -> NSBezierPath {
        let k = r.width / 24
        func p(_ x: CGFloat, _ y: CGFloat) -> NSPoint { NSPoint(x: r.minX + x * k, y: r.minY + y * k) }
        let s = NSBezierPath()
        s.move(to: p(12, 2))
        s.line(to: p(4, 5))
        s.line(to: p(4, 11))
        s.curve(to: p(12, 22), controlPoint1: p(4, 16.05), controlPoint2: p(7.41, 20.76))
        s.curve(to: p(20, 11), controlPoint1: p(16.59, 20.76), controlPoint2: p(20, 16.05))
        s.line(to: p(20, 5))
        s.close()
        return s
    }

    /// The fork as a centre line; stroke it with round caps.
    static func fork(in r: CGRect) -> NSBezierPath {
        let k = r.width / 24
        func p(_ x: CGFloat, _ y: CGFloat) -> NSPoint { NSPoint(x: r.minX + x * k, y: r.minY + y * k) }
        let f = NSBezierPath()
        f.move(to: p(8.2, 8.8)); f.line(to: p(12, 12.6)); f.line(to: p(15.8, 8.8))
        f.move(to: p(12, 12.6)); f.line(to: p(12, 17.4))
        f.lineCapStyle = .round
        f.lineJoinStyle = .miter
        return f
    }

    /// The mark as a template image for the menu bar. `filled`: on. `outline`: off or busy
    /// (AppKit dims it when off). `alert`: filled with a dot cut out, for blocked or failed.
    static func image(_ style: Style, size: CGFloat = 18) -> NSImage {
        let img = NSImage(size: NSSize(width: size, height: size), flipped: true) { rect in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            let k = rect.width / 24
            NSColor.black.set()
            switch style {
            case .filled, .alert:
                shield(in: rect).fill()
                ctx.setBlendMode(.clear)
                let f = fork(in: rect); f.lineWidth = 2.4 * k; f.stroke()
                if style == .alert {
                    // A dot in the lower right, with a clear ring around it.
                    let c = NSPoint(x: rect.minX + 18.5 * k, y: rect.minY + 18.5 * k)
                    NSBezierPath(ovalIn: NSRect(x: c.x - 5.5 * k, y: c.y - 5.5 * k, width: 11 * k, height: 11 * k)).fill()
                    ctx.setBlendMode(.normal)
                    NSBezierPath(ovalIn: NSRect(x: c.x - 3.6 * k, y: c.y - 3.6 * k, width: 7.2 * k, height: 7.2 * k)).fill()
                }
                ctx.setBlendMode(.normal)
            case .outline:
                let s = shield(in: rect.insetBy(dx: 0.9 * k, dy: 0.9 * k))
                s.lineWidth = 1.8 * k; s.lineJoinStyle = .round; s.stroke()
                let f = fork(in: rect); f.lineWidth = 2.0 * k; f.stroke()
            }
            return true
        }
        img.isTemplate = true
        return img
    }
}

/// The mark for SwiftUI, filled with the current foreground style.
struct BrandMark: View {
    var body: some View {
        Canvas { ctx, size in
            let r = CGRect(origin: .zero, size: size)
            let fork = Path(Brand.fork(in: r).cgPath)
                .strokedPath(StrokeStyle(lineWidth: 2.4 * r.width / 24, lineCap: .round, lineJoin: .miter))
            ctx.fill(Path(Brand.shield(in: r).cgPath).subtracting(fork), with: .foreground)
        }
        .aspectRatio(1, contentMode: .fit)
    }
}
