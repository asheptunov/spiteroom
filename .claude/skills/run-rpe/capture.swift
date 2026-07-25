// capture.swift — capture a single window (owned by <pid>) to a PNG using
// ScreenCaptureKit.
//
// Why ScreenCaptureKit and not `screencapture -l <id>`: on macOS 15 (Sequoia)
// the legacy single-window capture path (`CGWindowListCreateImage`, which
// `screencapture -l` uses) was *obsoleted* — it returns "could not create image
// from window". Apple's own diagnostic says to use ScreenCaptureKit instead.
// SCScreenshotManager reads the window server's composited buffer, so it
// captures the GPU/OpenGL (glow) eframe canvas correctly and is independent of
// z-order/occlusion — the same properties `PrintWindow(PW_RENDERFULLCONTENT)`
// gives the Windows driver.
//
// Usage: swift capture.swift <pid> <out.png>
// Exit: 0 wrote the PNG; 3 no capturable window for <pid>; 4 capture failed
// (including the Screen Recording permission gate — see the stderr message).

import AppKit
import CoreGraphics
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

guard CommandLine.arguments.count == 3,
    let pid = Int(CommandLine.arguments[1])
else {
    FileHandle.standardError.write(Data("usage: capture.swift <pid> <out.png>\n".utf8))
    exit(2)
}
let outPath = CommandLine.arguments[2]

func die(_ msg: String, _ code: Int32) -> Never {
    FileHandle.standardError.write(Data((msg + "\n").utf8))
    exit(code)
}

// --- Resolve the target window: the largest on-screen window owned by <pid>. ---
// eframe apps have one real top-level window, but transient menu/tooltip layers
// can register separately — take the largest-area window so we never grab a
// sliver.
let contentSema = DispatchSemaphore(value: 0)
var shareable: SCShareableContent?
var shareErr: Error?
SCShareableContent.getExcludingDesktopWindows(false, onScreenWindowsOnly: true) { content, err in
    shareable = content
    shareErr = err
    contentSema.signal()
}
contentSema.wait()

if let err = shareErr as NSError?, shareable == nil {
    // -3801 = "The user declined TCCs …": Screen Recording permission is not
    // granted to the host process (e.g. Terminal). This is the single most
    // common failure; make the fix actionable rather than a bare exit 4.
    if err.code == -3801 {
        die(
            "capture failed: Screen Recording permission is not granted to this "
                + "process's host app.\nGrant it in System Settings → Privacy & "
                + "Security → Screen Recording (enable the terminal or Claude host "
                + "app), then fully quit and relaunch that app and retry.",
            4)
    }
    die("capture failed: could not query shareable content: \(err)", 4)
}
guard let content = shareable else { die("capture failed: no shareable content", 4) }

let mine = content.windows.filter { $0.owningApplication?.processID == pid_t(pid) }
guard
    let win = mine.max(by: {
        ($0.frame.width * $0.frame.height) < ($1.frame.width * $1.frame.height)
    })
else {
    die("no capturable window for pid \(pid)", 3)
}

// --- Capture that window at native (Retina) resolution. ---
let scale = NSScreen.main?.backingScaleFactor ?? 2.0
let filter = SCContentFilter(desktopIndependentWindow: win)
let config = SCStreamConfiguration()
config.width = Int(win.frame.width * scale)
config.height = Int(win.frame.height * scale)
config.showsCursor = false

let shotSema = DispatchSemaphore(value: 0)
var cgImage: CGImage?
var shotErr: Error?
SCScreenshotManager.captureImage(contentFilter: filter, configuration: config) { image, err in
    cgImage = image
    shotErr = err
    shotSema.signal()
}
shotSema.wait()

if let err = shotErr as NSError?, cgImage == nil {
    if err.code == -3801 {
        die(
            "capture failed: Screen Recording permission is not granted. Grant it "
                + "in System Settings → Privacy & Security → Screen Recording, then "
                + "relaunch the host app.",
            4)
    }
    die("capture failed: \(err)", 4)
}
guard let image = cgImage else { die("capture failed: no image", 4) }

let url = URL(fileURLWithPath: outPath)
guard
    let dest = CGImageDestinationCreateWithURL(
        url as CFURL, UTType.png.identifier as CFString, 1, nil)
else {
    die("capture failed: could not create PNG at \(outPath)", 4)
}
CGImageDestinationAddImage(dest, image, nil)
guard CGImageDestinationFinalize(dest) else {
    die("capture failed: could not write PNG at \(outPath)", 4)
}
print("wrote \(outPath) (\(image.width)x\(image.height))")
