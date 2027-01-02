#!/usr/bin/env python3
"""Validate the iPad capability registry and its published spreadsheet."""
from __future__ import annotations

import csv
import posixpath
import re
import sys
import zipfile
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
PARITY = "docs/ios/parity.csv"
ACTIONS = "docs/ios/parity-actions.csv"
DECISIONS = "docs/ios/parity-decisions.csv"
WORKBOOK = "docs/ios/parity.xlsx"
LEGACY = "documentation/v2/parity.xlsx"
KEYMAP = "crates/rpe-gui/src/keymap.rs"

PARITY_HEADER = [
    "ID", "Area", "Capability", "Desktop status", "iPad status", "Scope",
    "Issue", "Desktop evidence", "iPad evidence", "Acceptance", "Decision",
    "V1 carryover", "Semantic actions",
]
ACTION_HEADER = [
    "ID", "Supported actions", "Missing actions", "Verification still needed",
]
WORKBOOK_HEADER = PARITY_HEADER[:6] + ACTION_HEADER[1:] + PARITY_HEADER[6:]
DECISION_HEADER = [
    "Decision", "Status", "Affected capability", "Current direction or proposal",
    "Basis", "Acceptance or outstanding question",
]
IPAD_STATUSES = {
    "Gap", "In progress", "Prototype", "Partial", "Engine verified", "Matched",
    "Blocked", "Excluded", "Deferred",
}
SCOPES = {"Parity", "Adapted", "Excluded", "Deferred", "Decision pending"}
DESKTOP_STATUSES = {"Implemented", "Unavailable", "Tracked separately"}

NS = {"x": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}
REL_ID = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"


def read_csv(path: Path, header: list[str]) -> list[dict[str, str]]:
    with path.open(encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source)
        if reader.fieldnames != header:
            raise ValueError(f"{path.name}: unexpected columns")
        rows = list(reader)
    for line, row in enumerate(rows, 2):
        if None in row or any(value is None for value in row.values()):
            raise ValueError(f"{path.name}:{line}: inconsistent column count")
    return rows


def sheet_members(archive: zipfile.ZipFile) -> dict[str, str]:
    book = ET.fromstring(archive.read("xl/workbook.xml"))
    relationships = ET.fromstring(archive.read("xl/_rels/workbook.xml.rels"))
    targets = {rel.attrib["Id"]: rel.attrib["Target"] for rel in relationships}
    sheets = {}
    for sheet in book.findall("x:sheets/x:sheet", NS):
        target = targets[sheet.attrib[REL_ID]]
        member = target.lstrip("/") if target.startswith("/") else posixpath.join("xl", target)
        sheets[sheet.attrib["name"]] = member
    return sheets


def xlsx_rows(path: Path) -> dict[str, list[list[str]]]:
    """Read saved cell values across named sheets, using only the standard library."""
    with zipfile.ZipFile(path) as archive:
        shared = []
        if "xl/sharedStrings.xml" in archive.namelist():
            strings = ET.fromstring(archive.read("xl/sharedStrings.xml"))
            shared = ["".join(item.itertext()) for item in strings.findall("x:si", NS)]
        sheets = {}
        for name, member in sheet_members(archive).items():
            table = ET.fromstring(archive.read(member))
            rows = []
            for row in table.findall("x:sheetData/x:row", NS):
                number = int(row.attrib["r"])
                while len(rows) < number:
                    rows.append([])
                cells = rows[number - 1]
                for cell in row.findall("x:c", NS):
                    column = 0
                    for letter in re.match(r"[A-Z]+", cell.attrib["r"]).group():
                        column = column * 26 + ord(letter) - ord("A") + 1
                    while len(cells) < column:
                        cells.append("")
                    value = cell.findtext("x:v", "", NS)
                    if cell.get("t") == "s":
                        value = shared[int(value)]
                    elif cell.get("t") == "inlineStr":
                        value = "".join(cell.find("x:is", NS).itertext())
                    cells[column - 1] = value
            sheets[name] = rows
    return sheets


def workbook_matches(
    saved: dict[str, list[list[str]]],
    parity: list[dict[str, str]],
    actions: list[dict[str, str]],
    decisions: list[dict[str, str]],
) -> list[str]:
    by_id = {row["ID"]: row for row in actions}
    expected = {
        "Parity": [WORKBOOK_HEADER, *[
            [row[column] if column in row else by_id[row["ID"]][column]
             for column in WORKBOOK_HEADER]
            for row in parity
        ]],
        "Decisions": [DECISION_HEADER, *[list(row.values()) for row in decisions]],
    }
    if set(saved) != set(expected) | {"Guide"}:
        return ["parity.xlsx: expected Parity, Decisions and Guide sheets"]
    errors = []
    for name, rows in expected.items():
        if len(saved[name]) != len(rows):
            errors.append(f"parity.xlsx: {name} row count differs from CSV")
        for number, (wanted, cells) in enumerate(zip(rows, saved[name]), 1):
            cells = cells + [""] * max(0, len(wanted) - len(cells))
            if wanted != cells:
                errors.append(f"parity.xlsx: {name} row {number} differs from CSV")
    guide_fields = {row[0] for row in saved["Guide"] if len(row) >= 2 and row[1].strip()}
    if not set(ACTION_HEADER[1:] + ["Blank action cells", "Scope and Decision", "Update the inventory"]) <= guide_fields:
        errors.append("parity.xlsx: Guide is missing action or scope instructions")
    return errors


def workbook_layout(path: Path, row_count: int) -> list[str]:
    """Check saved native table filters, identifying panes and legible action columns."""
    errors = []
    with zipfile.ZipFile(path) as archive:
        sheet = ET.fromstring(archive.read(sheet_members(archive)["Parity"]))
        pane = sheet.find("x:sheetViews/x:sheetView/x:pane", NS)
        if pane is None or (pane.get("xSplit"), pane.get("ySplit"), pane.get("state")) != ("3", "1", "frozen"):
            errors.append("parity.xlsx: freeze the header and identifying columns A:C")

        table_range = f"A1:P{row_count + 1}"
        tables = [ET.fromstring(archive.read(member)) for member in archive.namelist()
                  if re.fullmatch(r"xl/tables/table\d+\.xml", member)]
        table = next((item for item in tables if item.get("name") == "ParityCapabilities"), None)
        filter_element = table.find("x:autoFilter", NS) if table is not None else None
        if (table is None or table.get("ref") != table_range or filter_element is None
                or filter_element.get("ref") != table_range):
            errors.append("parity.xlsx: capability filters must include every action column and row")

        columns = sheet.findall("x:cols/x:col", NS)
        for index in range(7, 10):
            column = next((col for col in columns if int(col.get("min")) <= index <= int(col.get("max"))), None)
            if column is None or column.get("hidden") == "1" or not 35 <= float(column.get("width")) <= 65:
                errors.append(f"parity.xlsx: action column {index} needs a readable width")

        styles = ET.fromstring(archive.read("xl/styles.xml")).findall("x:cellXfs/x:xf", NS)
        for cell in sheet.findall("x:sheetData/x:row/x:c", NS):
            if not re.fullmatch(r"[G-I]\d+", cell.get("r", "")):
                continue
            alignment = styles[int(cell.get("s", "0"))].find("x:alignment", NS)
            if alignment is None or alignment.get("wrapText") != "1":
                errors.append(f"parity.xlsx: {cell.get('r')} needs wrapped text")
    return errors


def items(value: str) -> list[str]:
    return [item for item in value.split(";") if item]


def check_coverage(label: str, expected: set[str], actual: list[str]) -> list[str]:
    counts = Counter(actual)
    errors = []
    if expected - counts.keys():
        errors.append(f"{label}: missing {', '.join(sorted(expected - counts.keys()))}")
    if counts.keys() - expected:
        errors.append(f"{label}: unknown {', '.join(sorted(counts.keys() - expected))}")
    for key, count in counts.items():
        if count > 1:
            errors.append(f"{label}: {key} is assigned to {count} capabilities")
    return errors


def validate_actions(parity: list[dict[str, str]], actions: list[dict[str, str]]) -> list[str]:
    errors = check_coverage("Action records", {row["ID"] for row in parity}, [row["ID"] for row in actions])
    by_id = {row["ID"]: row for row in actions}
    for row in parity:
        identifier = row["ID"]
        if identifier not in by_id:
            continue
        action = by_id[identifier]
        supported, missing, verification = (action[column].strip() for column in ACTION_HEADER[1:])
        if any(action[column] != action[column].strip() for column in ACTION_HEADER[1:]):
            errors.append(f"{identifier}: action fields need trimmed text or an empty cell")
        status = row["iPad status"]
        if status in {"Partial", "Matched", "Engine verified", "Prototype"} and not supported:
            errors.append(f"{identifier}: {status} needs supported actions or qualified engine evidence")
        if status == "Partial" and not (missing or verification):
            errors.append(f"{identifier}: Partial needs missing actions or verification still needed")
        if status == "Gap" and not missing:
            errors.append(f"{identifier}: Gap needs missing actions")
        if status in {"Matched", "Excluded", "Deferred"} and missing:
            errors.append(f"{identifier}: {status} conflicts with recorded missing actions")
        if status == "Matched" and verification:
            errors.append(f"{identifier}: Matched conflicts with outstanding verification")
    return errors


def semantic_actions(path: Path) -> set[str]:
    source = path.read_text(encoding="utf-8")
    body = re.search(r"^pub enum Action \{\n(.*?)^\}", source, re.M | re.S)
    if body is None:
        raise ValueError(f"{path}: cannot locate Action enum")
    actions = set(re.findall(r"^    ([A-Z]\w*)\b", body.group(1), re.M))
    if not actions:
        raise ValueError(f"{path}: no Action variants found")
    return actions


def validate_registry(
    root: Path, parity: list[dict[str, str]], decisions: list[dict[str, str]],
) -> list[str]:
    errors = []
    decision_ids = {}
    for row in decisions:
        identifier = row["Decision"]
        if not re.fullmatch(r"D-\d+", identifier) or identifier in decision_ids:
            errors.append(f"{identifier}: invalid or duplicate decision ID")
        decision_ids[identifier] = row["Status"]
        if row["Status"] not in {"Recorded", "Pending"} or any(not v for v in row.values()):
            errors.append(f"{identifier}: invalid status or empty decision field")
        for source in items(row["Basis"]):
            issue = re.fullmatch(
                r"#\d+|https://github\.com/asheptunov/spiteroom/issues/\d+#issuecomment-\d+",
                source,
            )
            if not issue and not (root / source).is_file():
                errors.append(f"{identifier}: missing basis {source}")

    ids = set()
    used_decisions = set()
    for row in parity:
        identifier = row["ID"]
        if not re.fullmatch(r"[A-Z]+-\d+", identifier) or identifier in ids:
            errors.append(f"{identifier}: invalid or duplicate capability ID")
        ids.add(identifier)
        for column in PARITY_HEADER[:10]:
            if not row[column].strip():
                errors.append(f"{identifier}: empty {column}")
        if not row["Issue"].isdigit() or int(row["Issue"]) <= 0:
            errors.append(f"{identifier}: invalid issue number")
        status = row["iPad status"]
        scope = row["Scope"]
        decision = row["Decision"]
        if status not in IPAD_STATUSES or scope not in SCOPES:
            errors.append(f"{identifier}: invalid iPad status or scope")
        if row["Desktop status"] not in DESKTOP_STATUSES:
            errors.append(f"{identifier}: invalid desktop status")
        for column in ("Desktop evidence", "iPad evidence"):
            if row[column] == "—":
                continue
            for source in items(row[column]):
                if not (root / source).is_file():
                    errors.append(f"{identifier}: missing {column} file {source}")
        if row["Desktop status"] == "Implemented" and row["Desktop evidence"] == "—":
            errors.append(f"{identifier}: implemented desktop capability needs evidence")
        if status in {"Prototype", "Partial", "Engine verified", "Matched"} and row["iPad evidence"] == "—":
            errors.append(f"{identifier}: {status} needs iPad evidence")
        if decision:
            used_decisions.add(decision)
            if decision not in decision_ids:
                errors.append(f"{identifier}: unknown decision {decision}")
        if scope in {"Excluded", "Deferred"} or status in {"Excluded", "Deferred"}:
            if scope != status or decision_ids.get(decision) != "Recorded":
                errors.append(f"{identifier}: exclusion or deferral needs a recorded scope decision")
        if (scope == "Decision pending") != (decision_ids.get(decision) == "Pending"):
            errors.append(f"{identifier}: pending scope and decision status disagree")
    unused = decision_ids.keys() - used_decisions
    if unused:
        errors.append(f"Unreferenced decisions: {', '.join(sorted(unused))}")
    legacy = xlsx_rows(root / LEGACY)
    legacy_ids = {
        cell for rows in legacy.values() for row in rows for cell in row
        if re.fullmatch(r"V1-\d+", cell)
    }
    if not legacy_ids:
        errors.append("Desktop V1 carryover workbook contains no feature IDs")
    errors.extend(check_coverage(
        "V1 carryover", legacy_ids,
        [item for row in parity for item in items(row["V1 carryover"])],
    ))
    errors.extend(check_coverage(
        "Semantic actions", semantic_actions(root / KEYMAP),
        [item for row in parity for item in items(row["Semantic actions"])],
    ))
    return errors


def main() -> int:
    try:
        parity = read_csv(ROOT / PARITY, PARITY_HEADER)
        actions = read_csv(ROOT / ACTIONS, ACTION_HEADER)
        decisions = read_csv(ROOT / DECISIONS, DECISION_HEADER)
        errors = validate_registry(ROOT, parity, decisions)
        action_errors = validate_actions(parity, actions)
        errors.extend(action_errors)
        if not action_errors:
            errors.extend(workbook_matches(xlsx_rows(ROOT / WORKBOOK), parity, actions, decisions))
            errors.extend(workbook_layout(ROOT / WORKBOOK, len(parity)))
    except (OSError, ValueError, KeyError, ET.ParseError, zipfile.BadZipFile) as error:
        print(f"iPad parity inventory: {error}", file=sys.stderr)
        return 1
    if errors:
        for error in errors:
            print(f"iPad parity inventory: {error}", file=sys.stderr)
        return 1
    print(f"iPad parity inventory: {len(parity)} capabilities, {len(decisions)} decisions validated.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
