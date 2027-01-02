#!/usr/bin/env python3
"""Extract durable checkpoint and screenshot evidence from a passing app run."""
import argparse
import hashlib
import json
from pathlib import Path

from run_app_acceptance import COAST, HILLS, PHASES


def summarize(directory):
    report = json.loads((directory / "report.json").read_text())
    capabilities = report.get("capabilities", [report.get("capability")])
    if report["status"] != "passed" or report["source_changed_during_run"]:
        raise ValueError("Expected a passing run from an unchanged source checkout")
    expected = {name: names for capability in capabilities
                for name, (names, _) in PHASES[capability].items()}
    if list(report["phases"]) != list(expected):
        raise ValueError("Unexpected phase sequence")
    summary = {key: report[key] for key in ("revision", "started_at", "status", "source_changed_during_run",
                                           "fixture", "initial_catalog")}
    summary["capabilities"] = capabilities
    summary["simulator"] = {key: report["simulator"][key] for key in ("model", "os", "runtime")}
    summary["phases"] = {}
    for name, phase in report["phases"].items():
        attachments = directory / phase["attachments"]
        manifest = json.loads((attachments / "manifest.json").read_text())
        images = [item for test in manifest for item in test["attachments"]
                  if item["exportedFileName"].endswith(".png")]
        if tuple(record["checkpoint"] for record in phase["checkpoints"]) != expected[name]:
            raise ValueError(f"Unexpected checkpoints in {name}")
        checkpoints = []
        for record in phase["checkpoints"]:
            checkpoint = record["checkpoint"]
            matches = [image for image in images if image["suggestedHumanReadableName"].startswith(checkpoint + "_")
                       and image["deviceId"] == report["simulator"]["udid"] and not image["isAssociatedWithFailure"]]
            if len(matches) != 1:
                raise ValueError(f"Expected one screenshot for {checkpoint}")
            screenshot = attachments / matches[0]["exportedFileName"]
            observed = {"checkpoint": checkpoint, "screenshot_sha256": hashlib.sha256(screenshot.read_bytes()).hexdigest()}
            for key in ("selected_rating", "selected_flag", "selected_label", "label_ink"):
                if key in record:
                    observed[key] = record[key]
            if "selected_rating" not in record:
                observed["grid_text"] = [entry["label"] for entry in record["text"]
                                         if entry["label"] in (COAST, HILLS) or entry["label"].startswith("Filters")
                                         or entry["label"].endswith("photos") or entry["label"].lower().endswith(("no flag", "pick", "reject"))]
            checkpoints.append(observed)
        summary["phases"][name] = {"checkpoints": checkpoints, "catalog": phase["catalog"]}
    cleanup = [{"action": entry["command"][2], "returncode": entry["returncode"]} for entry in report["commands"]
               if entry["log"] in ("shutdown-simulator.log", "delete-simulator.log")]
    if cleanup != [{"action": "shutdown", "returncode": 0}, {"action": "delete", "returncode": 0}]:
        raise ValueError("Expected simulator shutdown and deletion")
    summary["simulator_cleanup"] = cleanup
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.write_text(json.dumps(summarize(args.directory), indent=2) + "\n")


if __name__ == "__main__":
    main()
