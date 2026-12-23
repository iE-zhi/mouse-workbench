import AppKit

/// 仅记录采样区内收到的滚轮位移、精度、相位与四个标准修饰键。
struct WheelSample: Codable {
    let tMs: Double
    let x: Double
    let y: Double
    let precise: Bool
    let phase: UInt
    let momentum: UInt
    let modifiers: UInt
}

/// 原生接收端的按钮边沿；不记录坐标、键盘或窗口之外的输入。
struct ButtonSample: Codable {
    let tMs: Double
    let button: Int
    let edge: String
    let modifiers: UInt
    let clickCount: Int
}

@MainActor
final class SampleSurface: NSView {
    private(set) var rows: [WheelSample] = []
    private(set) var buttonRows: [ButtonSample] = []
    private(set) var buttonMode = false
    private var count: Int { buttonMode ? buttonRows.count : rows.count }
    private var started: TimeInterval?
    private let maxRows = 1000
    private let duration: TimeInterval = 15
    var onChange: ((Bool, Int) -> Void)?

    func start(buttons: Bool) {
        buttonMode = buttons
        rows.removeAll(keepingCapacity: true)
        buttonRows.removeAll(keepingCapacity: true)
        let start = ProcessInfo.processInfo.systemUptime
        started = start
        onChange?(true, 0)
        DispatchQueue.main.asyncAfter(deadline: .now() + duration) { [weak self] in
            guard let self, self.started == start else { return }
            self.stop()
        }
    }

    func stop() {
        started = nil
        onChange?(false, count)
    }

    private func elapsed(_ event: NSEvent) -> Double? {
        guard let started, window?.isKeyWindow == true,
              bounds.contains(convert(event.locationInWindow, from: nil)) else { return nil }
        let elapsed = ProcessInfo.processInfo.systemUptime - started
        guard elapsed >= 0, elapsed <= duration, count < maxRows else {
            stop()
            return nil
        }
        return elapsed * 1000
    }

    private func modifiers(_ event: NSEvent) -> UInt {
        let flags = event.modifierFlags
        return (flags.contains(.shift) ? 1 : 0) |
            (flags.contains(.control) ? 2 : 0) | (flags.contains(.option) ? 4 : 0) |
            (flags.contains(.command) ? 8 : 0)
    }

    private func changed() {
        if count >= maxRows { stop() } else { onChange?(true, count) }
    }

    override func scrollWheel(with event: NSEvent) {
        guard !buttonMode, let time = elapsed(event) else { return }
        rows.append(WheelSample(tMs: time, x: event.scrollingDeltaX, y: event.scrollingDeltaY,
                                precise: event.hasPreciseScrollingDeltas, phase: event.phase.rawValue,
                                momentum: event.momentumPhase.rawValue, modifiers: modifiers(event)))
        changed()
    }

    private func observe(_ event: NSEvent, edge: String) {
        guard buttonMode, (0..<8).contains(event.buttonNumber),
              let time = elapsed(event) else { return }
        buttonRows.append(ButtonSample(tMs: time, button: event.buttonNumber, edge: edge,
                                       modifiers: modifiers(event), clickCount: event.clickCount))
        changed()
    }

    override func mouseDown(with event: NSEvent) { observe(event, edge: "down") }
    override func mouseUp(with event: NSEvent) { observe(event, edge: "up") }
    override func rightMouseDown(with event: NSEvent) { observe(event, edge: "down") }
    override func rightMouseUp(with event: NSEvent) { observe(event, edge: "up") }
    override func otherMouseDown(with event: NSEvent) { observe(event, edge: "down") }
    override func otherMouseUp(with event: NSEvent) { observe(event, edge: "up") }
    override func mouseDragged(with event: NSEvent) { observe(event, edge: "drag") }
    override func rightMouseDragged(with event: NSEvent) { observe(event, edge: "drag") }
    override func otherMouseDragged(with event: NSEvent) { observe(event, edge: "drag") }

}

@MainActor
final class SampleController: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 350),
                                  styleMask: [.titled, .closable, .miniaturizable],
                                  backing: .buffered, defer: false)
    private let surface = SampleSurface(frame: NSRect(x: 20, y: 68, width: 500, height: 242))
    private let status = NSTextField(labelWithString: "未采样")
    private let mode = NSPopUpButton(frame: .zero, pullsDown: false)
    private lazy var start = NSButton(title: "开始采样", target: self, action: #selector(begin))
    private lazy var stop = NSButton(title: "停止", target: self, action: #selector(end))
    private lazy var save = NSButton(title: "导出 JSON", target: self, action: #selector(export))

    func applicationDidFinishLaunching(_ notification: Notification) {
        window.title = "本地鼠标验收窗口"
        window.delegate = self
        window.center()
        guard let root = window.contentView else { return }
        surface.wantsLayer = true
        surface.layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor
        surface.layer?.borderWidth = 1
        surface.layer?.borderColor = NSColor.separatorColor.cgColor
        root.addSubview(surface)
        mode.addItems(withTitles: ["滚轮", "鼠标按钮"])
        mode.frame = NSRect(x: 372, y: 9, width: 142, height: 30)
        root.addSubview(mode)
        let hint = NSTextField(labelWithString: "在框内执行一次待测动作；最多 15 秒或 1000 条。")
        hint.frame = NSRect(x: 20, y: 317, width: 500, height: 20)
        root.addSubview(hint)
        status.frame = NSRect(x: 20, y: 44, width: 500, height: 20)
        root.addSubview(status)
        for (i, button) in [start, stop, save].enumerated() {
            button.frame = NSRect(x: 20 + i * 116, y: 9, width: 108, height: 30)
            root.addSubview(button)
        }
        stop.isEnabled = false
        save.isEnabled = false
        surface.onChange = { [weak self] active, count in
            self?.status.stringValue = (active ? "采样中：" : "已停止：") + String(count)
            self?.start.isEnabled = !active
            self?.mode.isEnabled = !active
            self?.stop.isEnabled = active
            self?.save.isEnabled = !active && count > 0
        }
        window.makeKeyAndOrderFront(nil)
    }

    func windowDidResignKey(_ notification: Notification) { surface.stop() }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    @objc private func begin() { surface.start(buttons: mode.indexOfSelectedItem == 1) }
    @objc private func end() { surface.stop() }
    @objc private func export() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = surface.buttonMode ? "button-native.json" : "wheel-native.json"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
            let data = try surface.buttonMode ? encoder.encode(surface.buttonRows) : encoder.encode(surface.rows)
            try data.write(to: url, options: .atomic)
        } catch { status.stringValue = "导出失败：" + error.localizedDescription }
    }
}

@main
struct NativeScrollFixture {
    @MainActor static func main() {
        let app = NSApplication.shared
        let controller = SampleController()
        app.delegate = controller
        app.setActivationPolicy(.regular)
        withExtendedLifetime(controller) { app.run() }
    }
}
