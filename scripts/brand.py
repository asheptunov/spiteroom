#!/usr/bin/env python3
"""Read `brand.toml` for packaging scripts, tests, and CI workflows.

Uses Python 3.11+'s standard-library `tomllib` with a tiny fallback parser so
the script also works on older Python 3 runtimes without third-party packages.
"""

from __future__ import annotations

import argparse
import json
import re
import shlex
import sys
from pathlib import Path

try:
    import tomllib  # type: ignore[import-not-found]
except ModuleNotFoundError:  # pragma: no cover - Python < 3.11 fallback
    tomllib = None

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MANIFEST = ROOT / "brand.toml"

ENV_MAP = {
    "BRAND_DISPLAY_NAME": ("app", "display_name"),
    "BRAND_SLUG": ("app", "slug"),
    "BRAND_EXECUTABLE_NAME": ("app", "executable_name"),
    "BRAND_BUNDLE_NAME": ("app", "bundle_name"),
    "BRAND_DMG_VOLUME_NAME": ("app", "dmg_volume_name"),
    "BRAND_MACOS_ICON_STEM": ("app", "macos_icon_stem"),
    "BRAND_WINDOWS_ICON_FILE": ("app", "windows_icon_file"),
    "BRAND_MANUFACTURER": ("app", "manufacturer"),
    "BRAND_DNG_SOFTWARE": ("app", "dng_software"),
    "BRAND_APP_DIR": ("storage", "app_dir"),
    "BRAND_UNIX_APP_DIR": ("storage", "unix_app_dir"),
    "BRAND_MANAGED_LIBRARY_DIR": ("storage", "managed_library_dir"),
    "BRAND_HOME_DOTDIR": ("storage", "home_dotdir"),
    "BRAND_PRIVATE_PREFIX": ("storage", "private_prefix"),
    "BRAND_DIAGNOSTICS_SUFFIX": ("storage", "diagnostics_suffix"),
    "BRAND_DIAGNOSTICS_DEFAULT_NAME": ("storage", "diagnostics_default_name"),
    "BRAND_MACOS_BUNDLE_ID": ("platform", "macos_bundle_id"),
    "BRAND_WINDOWS_REGISTRY_KEY": ("platform", "windows_registry_key"),
    "BRAND_WINDOWS_UPGRADE_CODE": ("platform", "windows_upgrade_code"),
    "BRAND_GITHUB_OWNER": ("services", "github_owner"),
    "BRAND_GITHUB_REPO": ("services", "github_repo"),
    "BRAND_INTAKE_ENDPOINT": ("services", "intake_endpoint"),
    "BRAND_MCP_SERVER_NAME": ("services", "mcp_server_name"),
}

PLACEHOLDER_RE = re.compile(r"__[A-Z0-9_]+__")


def _fallback_parse(text: str) -> dict[str, dict[str, object]]:
    data: dict[str, dict[str, object]] = {}
    section = ""
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            section = line[1:-1].strip()
            data.setdefault(section, {})
            continue
        key, val = line.split("=", 1)
        data.setdefault(section, {})[key.strip()] = json.loads(val.strip())
    return data


def load(manifest: Path | None = None) -> dict[str, dict[str, object]]:
    path = manifest or DEFAULT_MANIFEST
    raw = path.read_text(encoding="utf-8")
    if tomllib is not None:
        return tomllib.loads(raw)
    return _fallback_parse(raw)


def get(data: dict[str, dict[str, object]], dotted: str) -> object:
    section, key = dotted.split(".", 1)
    return data[section][key]


def env_values(data: dict[str, dict[str, object]]) -> dict[str, str]:
    out: dict[str, str] = {}
    for env_name, (section, key) in ENV_MAP.items():
        value = data[section][key]
        if not isinstance(value, str):
            raise TypeError(f"{section}.{key} must be a string")
        out[env_name] = value
    out["BRAND_GITHUB_SLUG"] = f"{out['BRAND_GITHUB_OWNER']}/{out['BRAND_GITHUB_REPO']}"
    return out


def render_plist(template_path: Path, version: str, data: dict[str, dict[str, object]]) -> str:
    env = env_values(data)
    replacements = {
        "__PRODUCT_VERSION__": version,
        "__MACOS_BUNDLE_ID__": env["BRAND_MACOS_BUNDLE_ID"],
        "__DISPLAY_NAME__": env["BRAND_DISPLAY_NAME"],
        "__EXECUTABLE_NAME__": env["BRAND_EXECUTABLE_NAME"],
        "__MACOS_ICON_STEM__": env["BRAND_MACOS_ICON_STEM"],
    }
    text = template_path.read_text(encoding="utf-8")
    for placeholder, value in replacements.items():
        text = text.replace(placeholder, value)
    leftover = PLACEHOLDER_RE.findall(text)
    if leftover:
        raise ValueError(f"unsubstituted placeholders remain in Info.plist: {', '.join(leftover)}")
    return text


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--get", help="Print a single dotted key (e.g. app.display_name)")
    mode.add_argument("--sh", action="store_true", help="Print shell assignments for eval")
    mode.add_argument("--github-env", action="store_true", help="Print KEY=VALUE lines for GITHUB_ENV")
    mode.add_argument("--json", action="store_true", help="Print resolved flat JSON mapping")
    mode.add_argument("--render-plist", type=Path, help="Render an Info.plist template")
    parser.add_argument("--version", help="Product version for --render-plist")
    parser.add_argument("--out", type=Path, help="Output file for --render-plist")
    args = parser.parse_args(argv)

    data = load(args.manifest)
    if args.get:
        value = get(data, args.get)
        if isinstance(value, list):
            for item in value:
                print(item)
        else:
            print(value)
        return 0
    if args.sh:
        for k, v in env_values(data).items():
            print(f"{k}={shlex.quote(v)}")
        return 0
    if args.github_env:
        for k, v in env_values(data).items():
            print(f"{k}={v}")
        return 0
    if args.json:
        print(json.dumps(env_values(data), indent=2, sort_keys=True))
        return 0
    if args.render_plist:
        if not args.version:
            parser.error("--render-plist requires --version")
        rendered = render_plist(args.render_plist, args.version, data)
        if args.out:
            args.out.write_text(rendered, encoding="utf-8")
        else:
            sys.stdout.write(rendered)
        return 0
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
