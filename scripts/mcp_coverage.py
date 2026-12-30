"""Check MCP coverage declarations against the shipped tools and named tests."""
from __future__ import annotations

import re
from pathlib import Path

import release_notes

LISTING = Path("crates/rpe-agent/src/tools/listing.rs")
DISPATCH = Path("crates/rpe-agent/src/tools.rs")
ACTIONS = Path("crates/rpe-gui/src/keymap_mcp_tests.rs")


def available_tools(root: Path) -> set[str]:
    """Tool names that are both advertised and dispatched by the MCP server."""
    advertised = set(re.findall(r'\btool\(\s*"([a-z][a-z0-9_]*)"', (root / LISTING).read_text(encoding="utf-8")))
    dispatched = set(re.findall(r'^\s*"([a-z][a-z0-9_]*)"\s*=>', (root / DISPATCH).read_text(encoding="utf-8"), re.M))
    return advertised & dispatched


def valid_test(root: Path, reference: str) -> bool:
    """Evidence is a named Rust test in the MCP server or app bridge."""
    filename, sep, name = reference.partition("::")
    path = Path(filename)
    if not sep or not re.fullmatch(r"\w+", name) or path.is_absolute() or ".." in path.parts:
        return False
    if not filename.startswith(("crates/rpe-agent/", "crates/rpe-gui/src/agent_")):
        return False
    if path.suffix != ".rs" or not (root / path).is_file():
        return False
    source = (root / path).read_text(encoding="utf-8")
    return bool(re.search(
        r"^\s*#\[test\]\s*(?:#\[[^\n]+\]\s*)*fn\s+" + re.escape(name) + r"\s*\(", source, re.M
    ))


def declaration_error(root: Path, coverage: object, tools: set[str]) -> str | None:
    if not release_notes.valid_mcp_declaration(coverage):
        return release_notes.MCP_DECLARATION_HINT
    if "reason" in coverage:
        return None
    tool, test = coverage["tool"], coverage["test"]
    if tool not in tools:
        return f"MCP tool {tool!r} must be advertised and dispatched (see {LISTING})."
    if not valid_test(root, test):
        return f"MCP evidence {test!r} must name an existing server or app-bridge Rust test (path::test_name)."
    return None


def validate(root: Path, changed: list[str]) -> list[str]:
    tools = available_tools(root)
    errors = [
        f"{ACTIONS}: MCP tool {name!r} must be advertised and dispatched."
        for name in sorted(set(re.findall(
            r'Covered\(\s*"([^"]+)"', (root / ACTIONS).read_text(encoding="utf-8")
        )) - tools)
    ]
    directory = release_notes.FRAGMENT_DIR
    for filename in sorted(set(changed)):
        path = Path(filename)
        if path.parent != directory or path.suffix != ".json" or not (root / path).is_file():
            continue
        try:
            fragment = release_notes.load_json(root / path)
        except ValueError:
            continue  # The release-note gate reports malformed JSON.
        if not isinstance(fragment, dict):
            continue  # The release-note gate reports invalid fragments.
        if fragment.get("section") != "Added" and "mcp" not in fragment:
            continue
        error = declaration_error(root, fragment.get("mcp"), tools)
        if error:
            errors.append(f"{filename}: {error}")
    return errors
