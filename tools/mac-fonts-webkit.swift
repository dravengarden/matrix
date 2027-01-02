// mac-fonts-webkit.swift PLAN.json: shows each page of the plan in a WKWebView
// at device scale 2, as the Matrix app for Mac does, and writes what the page
// measured and a picture. Used by tools/mac-fonts-acceptance.ts.
import Cocoa
import WebKit

struct Plan: Decodable {
  struct Shot: Decodable { let name: String, width: Double, height: Double, dark: Bool }
  let url: String, out: String, start: String, measure: String, shots: [Shot]
}
let plan = try! JSONDecoder().decode(Plan.self, from: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
let app = NSApplication.shared
var shots = plan.shots
var kept: NSWindow?

func scale(_ view: WKWebView) {
  let name = NSSelectorFromString("_setOverrideDeviceScaleFactor:")
  guard view.responds(to: name) else { print("no device scale"); exit(3) }
  typealias Set = @convention(c) (AnyObject, Selector, CGFloat) -> Void
  unsafeBitCast(view.method(for: name), to: Set.self)(view, name, 2)
}

func next() {
  if shots.isEmpty { exit(0) }
  let shot = shots.removeFirst()
  let frame = NSRect(x: 0, y: 0, width: shot.width, height: shot.height)
  let setup = WKWebViewConfiguration()
  setup.websiteDataStore = .nonPersistent()
  setup.userContentController.addUserScript(
    WKUserScript(source: plan.start, injectionTime: .atDocumentStart, forMainFrameOnly: true))
  let view = WKWebView(frame: frame, configuration: setup)
  view.appearance = NSAppearance(named: shot.dark ? .darkAqua : .aqua)
  scale(view)
  let window = NSWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
  window.contentView = view
  window.orderFrontRegardless()
  kept = window
  view.load(URLRequest(url: URL(string: plan.url)!))
  DispatchQueue.main.asyncAfter(deadline: .now() + 8) {
    view.callAsyncJavaScript("return JSON.stringify(await (\(plan.measure))())", in: nil, in: .page) { result in
      guard case .success(let value) = result, let text = value as? String else { print(result); exit(4) }
      try! text.write(toFile: "\(plan.out)/webkit-\(shot.name).json", atomically: true, encoding: .utf8)
      view.takeSnapshot(with: nil) { image, _ in
        guard let data = image?.tiffRepresentation,
          let png = NSBitmapImageRep(data: data)?.representation(using: .png, properties: [:]) else { exit(5) }
        try! png.write(to: URL(fileURLWithPath: "\(plan.out)/webkit-\(shot.name).png"))
        next()
      }
    }
  }
}
next()
app.run()
