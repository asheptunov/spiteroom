// windowid.swift — print the CoreGraphics window id (kCGWindowNumber) of the
// largest on-screen window owned by a given process id.
//
// Used by gui-shot.sh to target `screencapture -l <id>` at the app's own
// window, resolved by PID rather than by app name (name matching is ambiguous
// when two instances run). eframe apps have exactly one real top-level window,
// but transient menu/tooltip layers can briefly register as separate window
// entries — so we pick the window with the largest bounds area, which is always
// the real content window and never a sliver.
//
// Usage: swift windowid.swift <pid>
// Prints the window id and exits 0 on success; exits 1 if no on-screen window
// owned by <pid> exists yet (the caller polls until it does).

import CoreGraphics
import Foundation

guard let pidArg = CommandLine.arguments.dropFirst().first, let pid = Int(pidArg) else {
    FileHandle.standardError.write(Data("usage: windowid.swift <pid>\n".utf8))
    exit(2)
}

guard
    let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]
else {
    exit(1)
}

var bestNumber = -1
var bestArea = -1.0
for w in windows {
    guard let owner = w[kCGWindowOwnerPID as String] as? Int, owner == pid else { continue }
    guard let number = w[kCGWindowNumber as String] as? Int else { continue }
    guard let bounds = w[kCGWindowBounds as String] as? [String: Any],
        let width = bounds["Width"] as? Double,
        let height = bounds["Height"] as? Double
    else { continue }
    let area = width * height
    if area > bestArea {
        bestArea = area
        bestNumber = number
    }
}

if bestNumber >= 0 {
    print(bestNumber)
    exit(0)
}
exit(1)
